import fs from 'node:fs';
import path from 'node:path';
import crypto from 'node:crypto';
import { execFileSync } from 'node:child_process';
import { MobileToolchainError, TOOLCHAIN_ERROR_CODES } from '../errors.js';

function decodeXmlEntities(s: string): string {
  return s
    .replace(/&lt;/g, '<')
    .replace(/&gt;/g, '>')
    .replace(/&quot;/g, '"')
    .replace(/&apos;/g, "'")
    .replace(/&#(\d+);/g, (_, code: string) => String.fromCodePoint(Number(code)))
    .replace(/&amp;/g, '&');
}

export function parseXmlPlist(xml: string): unknown {
  const s = xml
    .replace(/<\?xml[\s\S]*?\?>/g, '')
    .replace(/<!DOCTYPE[\s\S]*?>/g, '')
    .replace(/<!--[\s\S]*?-->/g, '');
  let i = 0;
  const skipWs = () => {
    while (i < s.length && s[i].trim() === '') i += 1;
  };
  interface XmlTag { name: string; closing: boolean; selfClose: boolean }
  const readTag = (): XmlTag => {
    skipWs();
    if (s[i] !== '<') throw new Error(`expected tag at offset ${i}`);
    const end = s.indexOf('>', i);
    if (end < 0) throw new Error('unclosed tag');
    let inner = s.slice(i + 1, end).trim();
    i = end + 1;
    const closing = inner.startsWith('/');
    if (closing) inner = inner.slice(1).trim();
    const selfClose = inner.endsWith('/');
    if (selfClose) inner = inner.slice(0, -1).trim();
    const name = inner.split(/\s+/)[0] ?? '';
    return { name, closing, selfClose };
  };
  const readTextUntilClose = (tagName: string): string => {
    const closeTag = `</${tagName}>`;
    const end = s.indexOf(closeTag, i);
    if (end < 0) throw new Error(`missing close tag ${closeTag}`);
    const txt = s.slice(i, end);
    i = end + closeTag.length;
    return decodeXmlEntities(txt);
  };
  const parseValue = (preTag?: XmlTag): unknown => {
    const tag = preTag ?? readTag();
    if (tag.closing) throw new Error(`unexpected closing tag ${tag.name}`);
    if (tag.selfClose) {
      if (tag.name === 'true') return true;
      if (tag.name === 'false') return false;
      if (tag.name === 'dict') return {};
      if (tag.name === 'array') return [];
      return '';
    }
    switch (tag.name) {
      case 'dict': {
        const out: Record<string, unknown> = {};
        for (;;) {
          skipWs();
          const next = readTag();
          if (next.closing && next.name === 'dict') break;
          if (next.name !== 'key' || next.closing) throw new Error('expected <key> in dict');
          const key = next.selfClose ? '' : readTextUntilClose('key');
          out[key] = parseValue();
        }
        return out;
      }
      case 'array': {
        const arr: unknown[] = [];
        for (;;) {
          skipWs();
          const next = readTag();
          if (next.closing && next.name === 'array') break;
          arr.push(parseValue(next));
        }
        return arr;
      }
      case 'true':
        readTextUntilClose('true');
        return true;
      case 'false':
        readTextUntilClose('false');
        return false;
      case 'string':
      case 'date':
        return readTextUntilClose(tag.name);
      case 'integer':
        return Number.parseInt(readTextUntilClose('integer').trim(), 10);
      case 'real':
        return Number.parseFloat(readTextUntilClose('real').trim());
      default:
        throw new Error(`unsupported plist tag ${tag.name}`);
    }
  };
  skipWs();
  const first = readTag();
  if (first.name === 'plist' && !first.closing) return parseValue();
  return parseValue(first);
}

export function readPlistDict(plistPath: string): Record<string, unknown> {
  const buf = fs.readFileSync(plistPath);
  if (buf.length >= 6 && buf.subarray(0, 6).toString('ascii') === 'bplist') {
    try {
      const out = execFileSync('plutil', ['-convert', 'json', '-o', '-', plistPath], {
        encoding: 'utf8',
        timeout: 5000,
        stdio: ['ignore', 'pipe', 'pipe'],
      });
      const parsed = JSON.parse(out) as unknown;
      if (parsed && typeof parsed === 'object' && !Array.isArray(parsed)) return parsed as Record<string, unknown>;
    } catch {
      throw new MobileToolchainError(TOOLCHAIN_ERROR_CODES.INFO_PLIST_INVALID, 'failed to convert binary Info.plist via plutil');
    }
  }
  try {
    const parsed = parseXmlPlist(buf.toString('utf8')) as unknown;
    if (parsed && typeof parsed === 'object' && !Array.isArray(parsed)) return parsed as Record<string, unknown>;
    throw new Error('plist root is not a dict');
  } catch (e) {
    throw new MobileToolchainError(TOOLCHAIN_ERROR_CODES.INFO_PLIST_INVALID, `invalid XML Info.plist: ${e instanceof Error ? e.message : String(e)}`);
  }
}

export interface DirectoryDigest {
  contentSha256: string;
  sizeBytes: number;
  fileCount: number;
  maxMtimeMs: number;
}

export function computeDirectoryDigest(rootDir: string): DirectoryDigest {
  const rootHash = crypto.createHash('sha256');
  let sizeBytes = 0;
  let fileCount = 0;
  let maxMtimeMs = 0;
  const scratch = Buffer.alloc(1024 * 1024);

  const walk = (dir: string, relPrefix: string) => {
    const entries = fs.readdirSync(dir).sort();
    for (const name of entries) {
      const abs = path.join(dir, name);
      const rel = relPrefix ? `${relPrefix}/${name}` : name;
      const st = fs.lstatSync(abs);
      if (st.mtimeMs > maxMtimeMs) maxMtimeMs = st.mtimeMs;
      if (st.isSymbolicLink()) {
        const target = fs.readlinkSync(abs);
        rootHash.update(`L\0${rel}\0${target}\n`);
      } else if (st.isDirectory()) {
        walk(abs, rel);
      } else if (st.isFile()) {
        const fh = crypto.createHash('sha256');
        const fd = fs.openSync(abs, 'r');
        try {
          let pos = 0;
          while (pos < st.size) {
            const n = fs.readSync(fd, scratch, 0, Math.min(scratch.length, st.size - pos), pos);
            if (n <= 0) break;
            fh.update(scratch.subarray(0, n));
            pos += n;
          }
        } finally {
          fs.closeSync(fd);
        }
        const fileSha = fh.digest('hex');
        rootHash.update(`F\0${rel}\0${fileSha}\n`);
        sizeBytes += st.size;
        fileCount += 1;
      }
    }
  };

  walk(rootDir, '');
  return { contentSha256: rootHash.digest('hex'), sizeBytes, fileCount, maxMtimeMs };
}

export interface AppFreshnessResult {
  ok: boolean;
  appPath: string;
  bundleId?: string;
  contentSha256?: string;
  sizeBytes: number;
  fileCount: number;
  mtimeMs: number;
  infoPlistMtimeMs?: number;
  reason?: string;
}

export function verifyAppBundleFresh(input: {
  appPath: string;
  builtAfterMs: number;
  expectedBundleId?: string;
}): AppFreshnessResult {
  const appPath = path.resolve(input.appPath);
  if (!fs.existsSync(appPath) || !fs.statSync(appPath).isDirectory()) {
    return { ok: false, appPath, sizeBytes: 0, fileCount: 0, mtimeMs: 0, reason: 'app_bundle_missing' };
  }
  const infoPlistPath = path.join(appPath, 'Info.plist');
  if (!fs.existsSync(infoPlistPath)) {
    return { ok: false, appPath, sizeBytes: 0, fileCount: 0, mtimeMs: 0, reason: 'info_plist_missing' };
  }
  const plistStat = fs.statSync(infoPlistPath);
  const infoPlistMtimeMs = plistStat.mtimeMs;
  const bundleIdVal = readPlistDict(infoPlistPath).CFBundleIdentifier;
  const bundleId = typeof bundleIdVal === 'string' ? bundleIdVal : undefined;
  const digest = computeDirectoryDigest(appPath);
  const effectiveMtimeMs = Math.max(infoPlistMtimeMs, digest.maxMtimeMs);

  const base: AppFreshnessResult = {
    ok: true,
    appPath,
    ...(bundleId !== undefined ? { bundleId } : {}),
    contentSha256: digest.contentSha256,
    sizeBytes: digest.sizeBytes,
    fileCount: digest.fileCount,
    mtimeMs: effectiveMtimeMs,
    infoPlistMtimeMs,
  };

  if (effectiveMtimeMs < input.builtAfterMs) {
    return { ...base, ok: false, reason: `app_bundle_not_fresh (mtime ${effectiveMtimeMs} < builtAfterMs ${input.builtAfterMs})` };
  }
  if (input.expectedBundleId !== undefined && bundleId !== input.expectedBundleId) {
    return { ...base, ok: false, reason: `bundle_id_mismatch (expected ${input.expectedBundleId})` };
  }
  return base;
}

export function assertAppBundleFresh(input: { appPath: string; builtAfterMs: number; expectedBundleId?: string }): AppFreshnessResult {
  const r = verifyAppBundleFresh(input);
  if (r.ok) return r;
  if (r.reason === 'app_bundle_missing') throw new MobileToolchainError(TOOLCHAIN_ERROR_CODES.APP_BUNDLE_MISSING, r.reason);
  if (r.reason?.startsWith('bundle_id_mismatch')) throw new MobileToolchainError(TOOLCHAIN_ERROR_CODES.BUNDLE_ID_MISMATCH, r.reason);
  throw new MobileToolchainError(TOOLCHAIN_ERROR_CODES.APP_BUNDLE_NOT_FRESH, r.reason ?? 'app bundle not fresh');
}

export function parseBuildSettingsAppPath(input: string | object): string | null {
  const data: unknown = typeof input === 'string' ? JSON.parse(input) : input;
  const entries = Array.isArray(data) ? data : [data];
  for (const e of entries) {
    if (!e || typeof e !== 'object') continue;
    const rec = e as Record<string, unknown>;
    const bs = (rec.buildSettings && typeof rec.buildSettings === 'object' ? rec.buildSettings : rec) as Record<string, unknown>;
    const dir = bs.TARGET_BUILD_DIR;
    const wrapper = bs.WRAPPER_NAME;
    if (typeof dir === 'string' && dir && typeof wrapper === 'string' && wrapper.endsWith('.app')) {
      return path.join(dir, wrapper);
    }
  }
  return null;
}
