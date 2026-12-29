import fs from 'node:fs';
import path from 'node:path';
import { getDefaultGlabRunner, type GlabRunner, type GlabUploadOptions } from './glab-runner.js';

export const UPLOAD_SCOPE = 'forge:write';
export const DEFAULT_MAX_UPLOAD_BYTES = 20 * 1024 * 1024;

export interface UploadTransport {
  glabUpload<T = Record<string, unknown>>(opts: GlabUploadOptions): Promise<T>;
}

export interface UploadMrAttachmentInput {
  project: string | number;
  filePath: string;
  hostname?: string | undefined;
  maxBytes?: number | undefined;
  altText?: string | undefined;
  kind?: 'screenshot' | 'image' | 'log' | 'artifact' | 'file' | undefined;
  allowSensitive?: boolean | undefined;
  sensitive?: boolean | undefined;
  endpointSuffix?: string | undefined;
}

export interface UploadedAttachment {
  markdown: string;
  url?: string | undefined;
  fullPath?: string | undefined;
  filePath: string;
  name: string;
  sizeBytes: number;
  sensitive: boolean;
  requiredScopes: readonly string[];
}

export interface UploadDeps {
  runner?: UploadTransport | GlabRunner | undefined;
  transport?: UploadTransport | undefined;
}

function resolveUploadTransport(deps: UploadDeps): UploadTransport {
  const t = deps.transport ?? deps.runner;
  if (t && typeof t.glabUpload === 'function') {
    return { glabUpload: (opts) => t.glabUpload(opts) };
  }
  const def = getDefaultGlabRunner();
  return { glabUpload: (opts) => def.glabUpload(opts) };
}

export async function uploadMrAttachment(input: UploadMrAttachmentInput, deps: UploadDeps = {}): Promise<UploadedAttachment> {
  if (!input.filePath || input.filePath.includes('\0')) {
    throw new Error('uploadMrAttachment requires a valid non-empty filePath');
  }
  const absPath = path.resolve(input.filePath);
  const st = fs.statSync(absPath);
  if (!st.isFile()) {
    throw new Error(`uploadMrAttachment path is not a regular file: ${absPath}`);
  }
  const maxBytes = input.maxBytes ?? DEFAULT_MAX_UPLOAD_BYTES;
  if (st.size > maxBytes) {
    const err = new Error(`upload file exceeds maxBytes (${st.size} > ${maxBytes}): ${path.basename(absPath)}`) as Error & { code?: string };
    err.code = 'UPLOAD_TOO_LARGE';
    throw err;
  }
  const isSensitive = Boolean(input.sensitive || (input.kind === 'screenshot' && input.allowSensitive !== true));
  if (input.kind === 'screenshot' && isSensitive && input.allowSensitive === false) {
    const err = new Error('screenshot upload blocked: sensitive screenshot policy disabled') as Error & { code?: string };
    err.code = 'UPLOAD_SENSITIVE_DENIED';
    throw err;
  }

  const transport = resolveUploadTransport(deps);
  const res = await transport.glabUpload<Record<string, unknown>>({
    projectPath: input.project,
    filePath: absPath,
    ...(input.hostname !== undefined ? { hostname: input.hostname } : {}),
    ...(input.endpointSuffix !== undefined ? { endpointSuffix: input.endpointSuffix } : {}),
  });

  const record = (res ?? {}) as Record<string, unknown>;
  const name = path.basename(absPath);
  const alt = (input.altText ?? name).replace(/[\]\n\r]/g, ' ');
  let markdown = typeof record.markdown === 'string' && record.markdown.trim().length > 0 ? record.markdown.trim() : '';
  const url = typeof record.url === 'string' ? record.url : undefined;
  const fullPath = typeof record.full_path === 'string' ? record.full_path : undefined;
  if (!markdown) {
    const target = fullPath ?? url;
    if (!target) {
      throw new Error(`upload response missing markdown and url for ${name}`);
    }
    markdown = `![${alt}](${target})`;
  }

  return {
    markdown,
    ...(url !== undefined ? { url } : {}),
    ...(fullPath !== undefined ? { fullPath } : {}),
    filePath: absPath,
    name,
    sizeBytes: st.size,
    sensitive: isSensitive,
    requiredScopes: [UPLOAD_SCOPE],
  };
}

export async function uploadAttachmentsMarkdown(
  project: string | number,
  filePaths: string[],
  options: Omit<UploadMrAttachmentInput, 'project' | 'filePath'> = {},
  deps: UploadDeps = {},
): Promise<{ markdowns: string[]; combinedMarkdown: string; uploads: UploadedAttachment[] }> {
  const uploads: UploadedAttachment[] = [];
  for (const fp of filePaths) {
    uploads.push(await uploadMrAttachment({ project, filePath: fp, ...options }, deps));
  }
  const markdowns = uploads.map((u) => u.markdown);
  return { markdowns, combinedMarkdown: markdowns.join('\n\n'), uploads };
}

export const uploadFileToProject = uploadMrAttachment;
