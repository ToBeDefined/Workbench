import fs from 'node:fs';
import crypto from 'node:crypto';
import { LogDigestSchema, ALGORITHM_VERSION, type LogDigester, type LogDigest, type LogDiagnostic, type LogFailure } from './types.js';

const MAX_ITEMS = 100;

export function normalizeLogLineForSignature(line: string): string {
  let s = line;
  // ISO timestamps & clock times
  s = s.replace(/\d{4}-\d{2}-\d{2}[T ]\d{2}:\d{2}:\d{2}(?:\.\d+)?(?:Z|[+-]\d{2}:?\d{2})?/g, '<TS>');
  s = s.replace(/\b\d{2}:\d{2}:\d{2}(?:\.\d+)?\b/g, '<TIME>');
  // Temp path prefixes (macOS /private/var/folders, /var/folders, /tmp with random suffix)
  s = s.replace(/(?:\/private)?\/var\/folders\/[^\s:'")]+/g, '<TMP>');
  s = s.replace(/\/tmp\/[^\s:'")]+/g, '<TMP>');
  s = s.replace(/file:\/\//g, '');
  s = s.replace(/\/Users\/[^/\s'"]+|\/home\/[^/\s'"]+/g, '<HOME>');
  // Line & column numbers on file:line:col or file(line,col)
  s = s.replace(/(\.[A-Za-z]{1,8})[:(]\d+(?::\d+)?\)?/g, '$1:<LINE>');
  s = s.replace(/\bline\s+\d+\b/gi, 'line <LINE>');
  // UUIDs and hex addresses / long hex IDs
  s = s.replace(/[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}/gi, '<UUID>');
  s = s.replace(/0x[0-9a-f]{4,}/gi, '<HEX>');
  s = s.replace(/\b[0-9a-f]{16,}\b/gi, '<HEX>');
  // Collapse remaining standalone small integers after "expected"/"actual" kept? Keep numbers except line context collapsed:
  s = s.replace(/\s+/g, ' ').trim().toLowerCase();
  return s;
}

function extractCode(message: string): string | undefined {
  const ts = message.match(/\b(TS\d{3,5})\b/);
  if (ts) return ts[1];
  const errNo = message.match(/\b([A-Z]{2,10}\d{3,6})\b/);
  return errNo ? errNo[1] : undefined;
}

export function digestText(text: string): LogDigest {
  const allLines = text.split(/\r?\n/);
  const nonEmptyLines = allLines.filter((l) => l.trim().length > 0);
  const tail = nonEmptyLines.slice(-30);

  const diagnostics: LogDiagnostic[] = [];
  const failures: LogFailure[] = [];

  for (const rawLine of allLines) {
    if (!rawLine.trim()) continue;

    // file.ts:12:5: error TS1234: msg  OR  file.swift:10: error: msg
    const m1 = rawLine.match(/([^\s():]+\.[A-Za-z]{1,8}):(\d+)(?::(\d+))?[^:\n]{0,40}:\s*(error|warning|note)\b:?\s*(.+)$/i);
    if (m1 && diagnostics.length < MAX_ITEMS) {
      const message = m1[5].trim();
      diagnostics.push({
        severity: m1[4].toLowerCase() === 'error' ? 'error' : m1[4].toLowerCase() === 'warning' ? 'warning' : 'info',
        file: m1[1],
        line: Number(m1[2]),
        message,
        ...(extractCode(message) ? { code: extractCode(message)! } : {}),
      });
      continue;
    }

    // Kotlin/Gradle `e: file://...: (12, 3): msg`
    const mKotlin = rawLine.match(/^(e|w):\s+file:\/\/([^\s:]+):?\s*\((\d+)(?:,\s*(\d+))?\)[:\s]+(.+)$/i);
    if (mKotlin && diagnostics.length < MAX_ITEMS) {
      diagnostics.push({
        severity: mKotlin[1].toLowerCase() === 'e' ? 'error' : 'warning',
        file: mKotlin[2],
        line: Number(mKotlin[3]),
        message: mKotlin[5].trim(),
      });
      continue;
    }

    const mPlainErr = rawLine.match(/(?:^|\s)\*{0,3}(error|fatal error|Error)\*{0,3}:\s*(.+)$/);
    if (mPlainErr && diagnostics.length < MAX_ITEMS) {
      diagnostics.push({ severity: 'error', message: mPlainErr[2].trim() });
    }

    // Failures (test names / assertion failures / vitest/junit/xctest markers)
    if (failures.length < MAX_ITEMS) {
      const f1 = rawLine.match(/^\s*(?:FAIL|✕|✗|✘|FAILED)\s+(?:.*\s)?([^:]+):\s*(.+)$/i);
      if (f1) {
        failures.push({ name: f1[1].trim(), message: f1[2].trim() });
        continue;
      }
      const f2 = rawLine.match(/(XCTAssert\w+\s+failed[^:]*:\s*.*|AssertionError(?:\s*\[[^\]]+\])?:\s*.*|Test .+ failed:\s*.*)$/);
      if (f2) {
        failures.push({ message: f2[1].trim() });
      }
    }
  }

  const sigParts: string[] = [];
  for (const d of diagnostics.filter((d) => d.severity === 'error').slice(0, 8)) {
    sigParts.push(`E|${d.code ?? ''}|${normalizeLogLineForSignature(d.message)}`);
  }
  for (const f of failures.slice(0, 8)) {
    sigParts.push(`F|${normalizeLogLineForSignature(f.name ?? '')}|${normalizeLogLineForSignature(f.message)}`);
  }
  if (sigParts.length === 0) {
    for (const t of tail.slice(-5)) {
      const n = normalizeLogLineForSignature(t);
      if (n) sigParts.push(`T|${n}`);
    }
  }

  const canonical = [...new Set(sigParts)].join('\n');
  const signatureHash = crypto.createHash('sha256').update(canonical, 'utf8').digest('hex');

  const errCount = diagnostics.filter((d) => d.severity === 'error').length;
  const warnCount = diagnostics.filter((d) => d.severity === 'warning').length;
  const summary = `${errCount} errors, ${warnCount} warnings, ${failures.length} failures across ${allLines.length} lines` +
    (diagnostics[0] ? `; first: ${diagnostics[0].message.slice(0, 200)}` : '') +
    (failures[0] ? `; failure: ${(failures[0].name ? failures[0].name + ' - ' : '') + failures[0].message.slice(0, 160)}` : '');

  return LogDigestSchema.parse({
    diagnostics,
    failures,
    tail,
    totalLines: allLines.length,
    summary,
    signatureHash,
    algorithmVersion: ALGORITHM_VERSION,
  });
}

export async function digestFile(filePath: string, maxBytes = 32 * 1024 * 1024): Promise<LogDigest> {
  const stat = fs.statSync(filePath);
  const fd = fs.openSync(filePath, 'r');
  try {
    const start = Math.max(0, stat.size - maxBytes);
    const len = Math.min(stat.size, maxBytes);
    const buf = Buffer.allocUnsafe(len);
    fs.readSync(fd, buf, 0, len, start);
    return digestText(buf.toString('utf8'));
  } finally {
    fs.closeSync(fd);
  }
}

export class TsLogDigester implements LogDigester {
  digestText(text: string): LogDigest {
    return digestText(text);
  }
  digestFile(filePath: string): Promise<LogDigest> {
    return digestFile(filePath);
  }
}

export function createTsLogDigester(): TsLogDigester {
  return new TsLogDigester();
}
