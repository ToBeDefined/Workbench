import fs from 'node:fs';
import path from 'node:path';
import crypto from 'node:crypto';
import { execFile } from 'node:child_process';
import { MobileToolchainError, TOOLCHAIN_ERROR_CODES } from '../errors.js';

export interface ArtifactFile {
  id: string;
  path: string;
  sizeBytes: number;
  filename?: string | undefined;
  name?: string | undefined;
  sha256?: string | undefined;
}

export interface ParsedFailure {
  testId: string;
  name: string;
  message: string;
  file?: string | undefined;
  line?: number | undefined;
  attachments: ArtifactFile[];
}

export interface ParsedTestReport {
  total: number;
  passed: number;
  failed: number;
  skipped: number;
  failures: ParsedFailure[];
  reportJsonPath: string;
  failuresTruncated: boolean;
  omittedFailures: number;
}

export type XcresultRunCmd = (
  argv: string[],
  opts?: { timeoutMs?: number; cwd?: string },
) => Promise<{ exitCode: number; stdout: string; stderr: string }> | { exitCode: number; stdout: string; stderr: string };

export interface XcresultToolCapabilities {
  mode: 'test-results' | 'legacy-get';
  supportsGetTestResults: boolean;
  supportsExportAttachments: boolean;
  supportsLegacyExportObject: boolean;
  summarySubcommand: string[];
  testsSubcommand: string[];
  exportAttachmentsSubcommand: string[];
  summaryArgv(xcresultPath: string): string[];
  testsArgv(xcresultPath: string): string[];
  exportAttachmentsArgv(xcresultPath: string, outputDir: string, onlyFailures?: boolean): string[];
  legacyGetRootArgv(xcresultPath: string, legacyFlag?: boolean): string[];
  legacyGetObjectArgv(xcresultPath: string, refId: string, legacyFlag?: boolean): string[];
  legacyExportObjectArgv(xcresultPath: string, payloadId: string, outputPath: string, legacyFlag?: boolean): string[];
}

export function detectXcresultToolCapabilities(helpText: string): XcresultToolCapabilities {
  const text = typeof helpText === 'string' ? helpText : '';
  const supportsGetTestResults =
    /^\s*test-results\s{2,}/m.test(text) ||
    /\bget test-results summary\b/.test(text) ||
    /USAGE:\s*xcresulttool get test-results\b/.test(text);
  const supportsExportAttachments =
    /^\s*attachments\s+Export attachments/m.test(text) ||
    /\bexport attachments \[/.test(text);
  const supportsLegacyExportObject = /\bexport\s+object\b/.test(text) || /\bexport attachment\b/.test(text);
  const mode: 'test-results' | 'legacy-get' = supportsGetTestResults ? 'test-results' : 'legacy-get';

  return {
    mode,
    supportsGetTestResults,
    supportsExportAttachments,
    supportsLegacyExportObject,
    summarySubcommand: ['get', 'test-results', 'summary'],
    testsSubcommand: ['get', 'test-results', 'tests'],
    exportAttachmentsSubcommand: ['export', 'attachments'],
    summaryArgv: (p) => ['xcrun', 'xcresulttool', 'get', 'test-results', 'summary', '--path', p],
    testsArgv: (p) => ['xcrun', 'xcresulttool', 'get', 'test-results', 'tests', '--path', p],
    exportAttachmentsArgv: (p, outDir, onlyFailures = false) => [
      'xcrun', 'xcresulttool', 'export', 'attachments', '--path', p, '--output-path', outDir,
      ...(onlyFailures ? ['--only-failures'] : []),
    ],
    legacyGetRootArgv: (p, legacyFlag = false) => [
      'xcrun', 'xcresulttool', 'get', ...(legacyFlag ? ['--legacy'] : []), '--format', 'json', '--path', p,
    ],
    legacyGetObjectArgv: (p, refId, legacyFlag = false) => [
      'xcrun', 'xcresulttool', 'get', ...(legacyFlag ? ['--legacy'] : []), '--path', p, '--id', refId, '--format', 'json',
    ],
    legacyExportObjectArgv: (p, payloadId, outputPath, legacyFlag = true) => [
      'xcrun', 'xcresulttool', 'export', 'object', ...(legacyFlag ? ['--legacy'] : []), '--path', p, '--id', payloadId, '--type', 'file', '--output-path', outputPath,
    ],
  };
}

function defaultRunCmd(): XcresultRunCmd {
  return (argv, opts) =>
    new Promise((resolve) => {
      execFile(argv[0], argv.slice(1), {
        timeout: opts?.timeoutMs ?? 60_000,
        maxBuffer: 64 * 1024 * 1024,
        shell: false,
        windowsHide: true,
      }, (err, stdout, stderr) => {
        if (!err) resolve({ exitCode: 0, stdout: String(stdout), stderr: String(stderr) });
        else {
          const e = err as Error & { code?: number | string; stdout?: string; stderr?: string };
          resolve({
            exitCode: typeof e.code === 'number' ? e.code : 1,
            stdout: String(e.stdout ?? stdout ?? ''),
            stderr: String(e.stderr ?? stderr ?? ''),
          });
        }
      });
    });
}

function isRecord(v: unknown): v is Record<string, unknown> {
  return typeof v === 'object' && v !== null && !Array.isArray(v);
}

function asArray(v: unknown): unknown[] {
  if (Array.isArray(v)) return v;
  if (isRecord(v) && Array.isArray(v.values)) return v.values;
  return [];
}

function sliceUtf8Bytes(str: string, maxBytes: number): string {
  const buf = Buffer.from(String(str ?? ''), 'utf8');
  if (buf.length <= maxBytes) return buf.toString('utf8');
  const out = buf.subarray(0, maxBytes).toString('utf8');
  return out.endsWith('\uFFFD') ? out.slice(0, -1) : out;
}

function sha256FileSync(filePath: string): string {
  const h = crypto.createHash('sha256');
  const scratch = Buffer.alloc(256 * 1024);
  const fd = fs.openSync(filePath, 'r');
  try {
    const size = fs.fstatSync(fd).size;
    let pos = 0;
    while (pos < size) {
      const n = fs.readSync(fd, scratch, 0, Math.min(scratch.length, size - pos), pos);
      if (n <= 0) break;
      h.update(scratch.subarray(0, n));
      pos += n;
    }
  } finally {
    fs.closeSync(fd);
  }
  return h.digest('hex');
}

function walkFiles(root: string): Map<string, string> {
  const byBase = new Map<string, string>();
  const walk = (dir: string) => {
    for (const e of fs.readdirSync(dir, { withFileTypes: true })) {
      const abs = path.join(dir, e.name);
      if (e.isDirectory()) walk(abs);
      else if (e.isFile() && !byBase.has(e.name)) byBase.set(e.name, abs);
    }
  };
  if (fs.existsSync(root) && fs.statSync(root).isDirectory()) walk(root);
  return byBase;
}

function safeResolveInside(rootDir: string, candidate: string): string | null {
  if (!fs.existsSync(candidate)) return null;
  const realRoot = fs.realpathSync(rootDir);
  const realCand = fs.realpathSync(candidate);
  if (realCand !== realRoot && !realCand.startsWith(realRoot + path.sep)) return null;
  if (!fs.statSync(realCand).isFile()) return null;
  return realCand;
}

function toArtifactFile(absPath: string, displayName?: string, id?: string): ArtifactFile {
  return {
    id: id ?? path.basename(absPath),
    path: absPath,
    filename: path.basename(absPath),
    ...(displayName !== undefined ? { name: displayName } : {}),
    sizeBytes: fs.statSync(absPath).size,
    sha256: sha256FileSync(absPath),
  };
}

interface TestCaseNodeInfo {
  testId: string;
  nodeId?: string | undefined;
  nodeUrl?: string | undefined;
  name: string;
  result: string;
  file?: string | undefined;
  line?: number | undefined;
  failureMessages: string[];
  attachmentNames: string[];
  raw: Record<string, unknown>;
}

function collectTestCaseNodes(root: unknown): TestCaseNodeInfo[] {
  const out: TestCaseNodeInfo[] = [];
  const visit = (node: unknown) => {
    if (!isRecord(node)) return;
    const nodeType = typeof node.nodeType === 'string' ? node.nodeType : '';
    const children = asArray(node.children);
    if (nodeType === 'Test Case' || (!nodeType && ('testStatus' in node || 'testIdentifierString' in node) && children.length === 0)) {
      const sid = typeof node.nodeIdentifier === 'string' && node.nodeIdentifier ? node.nodeIdentifier : '';
      const surl = typeof node.nodeIdentifierURL === 'string' && node.nodeIdentifierURL ? node.nodeIdentifierURL : '';
      const name = typeof node.name === 'string' ? node.name : sid || 'unknown-test';
      const testId = sid || surl || (typeof node.testIdentifierString === 'string' ? node.testIdentifierString : name);
      const sl = isRecord(node.sourceLocation) ? node.sourceLocation : null;
      let file = sl && typeof sl.filePath === 'string' ? sl.filePath : undefined;
      let line = sl && typeof sl.lineNumber === 'number' ? sl.lineNumber : undefined;
      const failureMessages: string[] = [];
      const attachmentNames: string[] = [];

      const walkKids = (kids: unknown[]) => {
        for (const k of kids) {
          if (!isRecord(k)) continue;
          const kt = typeof k.nodeType === 'string' ? k.nodeType : '';
          if (kt === 'Failure Message') {
            const msg = typeof k.details === 'string' && k.details ? k.details : typeof k.name === 'string' ? k.name : '';
            if (msg) failureMessages.push(msg);
          } else if (kt === 'Source Code Reference' || kt === 'Source Code Location') {
            const ksl = isRecord(k.sourceLocation) ? k.sourceLocation : null;
            if (ksl && typeof ksl.filePath === 'string') {
              if (!file) file = ksl.filePath;
              if (line === undefined && typeof ksl.lineNumber === 'number') line = ksl.lineNumber;
            }
          } else if (kt === 'Attachment') {
            if (typeof k.name === 'string' && k.name) attachmentNames.push(k.name);
            if (typeof k.details === 'string' && k.details) attachmentNames.push(k.details);
          }
          walkKids(asArray(k.children));
        }
      };
      walkKids(children);
      const result = typeof node.result === 'string' ? node.result : typeof node.testStatus === 'string' ? node.testStatus : 'Unknown';
      out.push({
        testId,
        ...(sid ? { nodeId: sid } : {}),
        ...(surl ? { nodeUrl: surl } : {}),
        name,
        result,
        ...(file !== undefined ? { file } : {}),
        ...(line !== undefined ? { line } : {}),
        failureMessages,
        attachmentNames,
        raw: node,
      });
      return;
    }
    for (const c of children) visit(c);
    if (Array.isArray(node.testNodes)) for (const c of node.testNodes) visit(c);
  };
  if (isRecord(root) && Array.isArray(root.testNodes)) {
    for (const n of root.testNodes) visit(n);
  } else {
    visit(root);
  }
  return out;
}

function isFailedResult(r: string): boolean {
  const s = r.toLowerCase();
  return s === 'failed' || s === 'failure' || (s.includes('fail') && !s.includes('expected'));
}

function parseSummaryTestFailures(summary: Record<string, unknown>, testCases: TestCaseNodeInfo[]): ParsedFailure[] {
  const usedCaseIdx = new Set<number>();
  const out: ParsedFailure[] = [];
  const rawTf = asArray(summary.testFailures);

  const findCaseFor = (tf: Record<string, unknown>): TestCaseNodeInfo | undefined => {
    const sid = typeof tf.testIdentifierString === 'string' ? tf.testIdentifierString : '';
    const surl = typeof tf.testIdentifierURL === 'string' ? tf.testIdentifierURL : '';
    const name = typeof tf.testName === 'string' ? tf.testName : '';
    for (let i = 0; i < testCases.length; i++) {
      if (usedCaseIdx.has(i)) continue;
      const c = testCases[i];
      if (sid && (c.nodeId === sid || c.testId === sid)) { usedCaseIdx.add(i); return c; }
      if (surl && c.nodeUrl === surl) { usedCaseIdx.add(i); return c; }
    }
    for (let i = 0; i < testCases.length; i++) {
      if (usedCaseIdx.has(i)) continue;
      const c = testCases[i];
      if (name && c.name === name) { usedCaseIdx.add(i); return c; }
    }
    return undefined;
  };

  for (const item of rawTf) {
    if (!isRecord(item)) continue;
    const matched = findCaseFor(item);
    const testId = typeof item.testIdentifierString === 'string' && item.testIdentifierString
      ? item.testIdentifierString
      : typeof item.testIdentifierURL === 'string' && item.testIdentifierURL
        ? item.testIdentifierURL
        : matched?.testId ?? String(item.testIdentifier ?? item.testName ?? 'unknown-test');
    const name = typeof item.testName === 'string' && item.testName ? item.testName : matched?.name ?? testId;
    const baseMsg = typeof item.failureText === 'string' ? item.failureText : '';
    const nodeMsg = matched?.failureMessages.join('\n') ?? '';
    const message = sliceUtf8Bytes(nodeMsg || baseMsg || name, 4096);
    const file = matched?.file;
    const line = matched?.line;
    out.push({
      testId,
      name,
      message,
      ...(file !== undefined ? { file } : {}),
      ...(line !== undefined ? { line } : {}),
      attachments: [],
      ...(matched ? { _caseInfo: matched } : {}),
    } as ParsedFailure & { _caseInfo?: TestCaseNodeInfo });
  }

  for (let i = 0; i < testCases.length; i++) {
    if (usedCaseIdx.has(i)) continue;
    const c = testCases[i];
    if (!isFailedResult(c.result)) continue;
    if (out.some((f) => f.testId === c.testId)) continue;
    out.push({
      testId: c.testId,
      name: c.name,
      message: sliceUtf8Bytes(c.failureMessages.join('\n') || c.name, 4096),
      ...(c.file !== undefined ? { file: c.file } : {}),
      ...(c.line !== undefined ? { line: c.line } : {}),
      attachments: [],
      _caseInfo: c,
    } as ParsedFailure & { _caseInfo?: TestCaseNodeInfo });
  }

  return out;
}

function countCasesFromTree(testCases: TestCaseNodeInfo[]): { total: number; passed: number; failed: number; skipped: number } {
  let passed = 0, failed = 0, skipped = 0;
  for (const c of testCases) {
    const r = c.result.toLowerCase();
    if (r === 'passed' || r === 'success') passed += 1;
    else if (r === 'skipped') skipped += 1;
    else if (isFailedResult(r)) failed += 1;
  }
  return { total: testCases.length, passed, failed, skipped };
}

async function exportModernAttachments(opts: {
  xcresultPath: string;
  attachmentsDir: string;
  runCmd: XcresultRunCmd;
  caps: XcresultToolCapabilities;
  failures: Array<ParsedFailure & { _caseInfo?: TestCaseNodeInfo }>;
}): Promise<void> {
  const { xcresultPath, attachmentsDir, runCmd, caps, failures } = opts;
  fs.mkdirSync(attachmentsDir, { recursive: true, mode: 0o700 });

  if (caps.supportsExportAttachments) {
    let exp = await runCmd(caps.exportAttachmentsArgv(xcresultPath, attachmentsDir, true), { timeoutMs: 120_000 });
    if (exp.exitCode !== 0) exp = await runCmd(caps.exportAttachmentsArgv(xcresultPath, attachmentsDir, false), { timeoutMs: 120_000 });

    const manifestPath = path.join(attachmentsDir, 'manifest.json');
    let manifestEntries: Array<{ testIdentifier: string; testIdentifierURL?: string; files: Array<{ exportedFileName: string; suggestedHumanReadableName?: string }> }> = [];
    if (fs.existsSync(manifestPath)) {
      try {
        const raw = JSON.parse(fs.readFileSync(manifestPath, 'utf8')) as unknown;
        const arr = Array.isArray(raw) ? raw : isRecord(raw) && Array.isArray(raw.attachments) ? raw.attachments : [];
        manifestEntries = arr.filter(isRecord).map((e) => ({
          testIdentifier: typeof e.testIdentifier === 'string' ? e.testIdentifier : '',
          ...(typeof e.testIdentifierURL === 'string' ? { testIdentifierURL: e.testIdentifierURL } : {}),
          files: asArray(e.attachments).filter(isRecord).map((a) => ({
            exportedFileName: String(a.exportedFileName ?? a.filename ?? ''),
            ...(typeof a.suggestedHumanReadableName === 'string' ? { suggestedHumanReadableName: a.suggestedHumanReadableName } : {}),
          })).filter((f) => f.exportedFileName !== ''),
        }));
      } catch {
        manifestEntries = [];
      }
    }

    const byBase = walkFiles(attachmentsDir);
    const realRoot = fs.existsSync(attachmentsDir) ? fs.realpathSync(attachmentsDir) : null;
    const findExported = (exportedFileName: string): string | null => {
      const base = path.basename(exportedFileName);
      const direct = path.join(attachmentsDir, base);
      const cand = fs.existsSync(direct) ? direct : byBase.get(base);
      if (!cand || !realRoot) return null;
      return safeResolveInside(attachmentsDir, cand);
    };

    for (const f of failures) {
      const info = f._caseInfo;
      const found = new Map<string, ArtifactFile>();
      for (const entry of manifestEntries) {
        const testMatches =
          entry.testIdentifier === f.testId ||
          entry.testIdentifier === f.name ||
          (info?.nodeUrl && entry.testIdentifier === info.nodeUrl) ||
          (info?.nodeId && entry.testIdentifier === info.nodeId) ||
          (entry.testIdentifierURL && (entry.testIdentifierURL === info?.nodeUrl || entry.testIdentifierURL === f.testId));
        for (const file of entry.files) {
          const byNameRef = info?.attachmentNames.some((n) => n === file.exportedFileName || n === file.suggestedHumanReadableName || n === path.basename(file.exportedFileName));
          if (!testMatches && !byNameRef) continue;
          const abs = findExported(file.exportedFileName);
          if (!abs) continue;
          if (found.size >= 20) break;
          found.set(abs, toArtifactFile(abs, file.suggestedHumanReadableName, path.basename(file.exportedFileName)));
        }
      }
      f.attachments = [...found.values()];
    }
    return;
  }

  // Legacy export object by payloadId fallback.
  for (const f of failures) {
    const rawAtts: Array<{ payloadId?: string; id?: string; filename?: string; name?: string }> = [];
    if (f._caseInfo) {
      const inline = asArray(f._caseInfo.raw.attachments);
      for (const a of inline) if (isRecord(a)) rawAtts.push(a as { payloadId?: string });
    }
    for (let i = 0; i < rawAtts.length && i < 20; i++) {
      const a = rawAtts[i];
      const pid = a.payloadId ?? a.id;
      if (!pid) continue;
      const fname = path.basename(a.filename ?? a.name ?? pid).replace(/[^A-Za-z0-9._-]/g, '_');
      const outPath = path.join(attachmentsDir, `${f.testId.replace(/[^A-Za-z0-9_.-]/g, '_').slice(0, 40)}-${i}-${fname}`);
      let r = await runCmd(caps.legacyExportObjectArgv(xcresultPath, pid, outPath, true), { timeoutMs: 60_000 });
      if (r.exitCode !== 0 || !fs.existsSync(outPath)) {
        r = await runCmd(caps.legacyExportObjectArgv(xcresultPath, pid, outPath, false), { timeoutMs: 60_000 });
      }
      const safe = safeResolveInside(attachmentsDir, outPath);
      if (safe) f.attachments.push(toArtifactFile(safe, a.filename ?? fname, pid));
    }
  }
}

function legacyLocationFromFailureSummary(fsItem: Record<string, unknown>): { file?: string | undefined; line?: number | undefined } {
  const loc = isRecord(fsItem.sourceCodeContext) && isRecord(fsItem.sourceCodeContext.location)
    ? fsItem.sourceCodeContext.location
    : isRecord(fsItem.sourceCodeContext) && isRecord(fsItem.sourceCodeContext.locationInWorkspace)
      ? fsItem.sourceCodeContext.locationInWorkspace
      : null;
  const file = (typeof fsItem.fileNameInProject === 'string' && fsItem.fileNameInProject) ||
    (typeof fsItem.fileName === 'string' && fsItem.fileName) ||
    (loc && typeof loc.filePath === 'string' ? loc.filePath : '') || '';
  const line = typeof fsItem.lineNumber === 'number' ? fsItem.lineNumber : undefined;
  return { ...(file ? { file } : {}), ...(line !== undefined ? { line } : {}) };
}

function walkLegacySummaries(root: Record<string, unknown>): { total: number; passed: number; failed: number; skipped: number; failures: Array<ParsedFailure & { _legacyAtts?: Array<{ payloadId?: string; filename?: string }> }> } {
  let total = 0, passed = 0, failed = 0, skipped = 0;
  const failures: Array<ParsedFailure & { _legacyAtts?: Array<{ payloadId?: string; filename?: string }> }> = [];

  const visit = (node: unknown) => {
    if (!isRecord(node)) return;
    const status = typeof node.testStatus === 'string' ? node.testStatus : '';
    const subTests = [
      ...asArray(node.subTests),
      ...asArray(node.tests),
      ...asArray(node.testableSummaries),
      ...asArray(node.summaries),
    ];
    if (subTests.length > 0) {
      for (const s of subTests) visit(s);
      if (!status) return;
    }
    if (!status && subTests.length > 0) return;
    if (!status && !('testIdentifierString' in node) && !('failureSummaries' in node)) return;
    total += 1;
    if (status === 'Success' || status === 'Passed' || status === 'expected failure') passed += 1;
    else if (status === 'Skipped') skipped += 1;
    else if (status === 'Failure' || status === 'Failed') {
      failed += 1;
      const name = typeof node.name === 'string' ? node.name : 'unknown-test';
      const testId = typeof node.testIdentifierString === 'string' && node.testIdentifierString ? node.testIdentifierString : name;
      const fsumm = isRecord(node.failureSummaries) ? asArray(node.failureSummaries.failureSummaries) : asArray(node.failureSummaries);
      const first = fsumm.length > 0 && isRecord(fsumm[0]) ? fsumm[0] : null;
      const message = sliceUtf8Bytes(first && typeof first.message === 'string' ? first.message : name, 4096);
      const loc = first ? legacyLocationFromFailureSummary(first) : {};
      const atts: Array<{ payloadId?: string; filename?: string }> = [];
      for (const fsIt of fsumm) {
        if (!isRecord(fsIt)) continue;
        for (const a of asArray(fsIt.attachments)) {
          if (!isRecord(a)) continue;
          const pid = typeof a.payloadId === 'string' ? a.payloadId : typeof a.id === 'string' ? a.id : undefined;
          const fn = typeof a.filename === 'string' ? a.filename : typeof a.name === 'string' ? a.name : undefined;
          if (pid) atts.push({ payloadId: pid, ...(fn !== undefined ? { filename: fn } : {}) });
        }
      }
      failures.push({ testId, name, message, ...loc, attachments: [], _legacyAtts: atts });
    }
  };

  for (const s of asArray(root.summaries)) visit(s);
  for (const s of asArray(root.testableSummaries)) visit(s);
  for (const s of asArray(root.tests)) visit(s);
  if (total === 0 && Array.isArray(root.failures)) {
    for (const f of root.failures) {
      if (!isRecord(f)) continue;
      failed += 1;
      failures.push({
        testId: String(f.testId ?? f.testIdentifier ?? f.name ?? `f-${failed}`),
        name: String(f.name ?? f.testName ?? 'test'),
        message: sliceUtf8Bytes(String(f.message ?? f.failureText ?? ''), 4096),
        attachments: [],
      });
    }
  }
  const t = typeof root.total === 'number' ? root.total : typeof root.totalTestCount === 'number' ? root.totalTestCount : total;
  const p = typeof root.passed === 'number' ? root.passed : typeof root.passedTests === 'number' ? root.passedTests : passed;
  const fCount = typeof root.failed === 'number' ? root.failed : typeof root.failedTests === 'number' ? root.failedTests : failed;
  const sCount = typeof root.skipped === 'number' ? root.skipped : typeof root.skippedTests === 'number' ? root.skippedTests : skipped;
  return { total: t, passed: p, failed: fCount, skipped: sCount, failures };
}

export async function parseXcresult(input: {
  xcresultPath: string;
  outDir: string;
  runCmd?: XcresultRunCmd;
  helpText?: string;
  maxFailureMessageBytes?: number;
  maxTotalBytes?: number;
}): Promise<ParsedTestReport> {
  const { xcresultPath, outDir } = input;
  if (!xcresultPath || !outDir) throw new MobileToolchainError(TOOLCHAIN_ERROR_CODES.INVALID_INPUT, 'xcresultPath and outDir are required');
  const runCmd = input.runCmd ?? defaultRunCmd();
  const maxFailureBytes = input.maxFailureMessageBytes ?? 4096;
  const maxTotalBytes = Math.max(4096, input.maxTotalBytes ?? 256 * 1024);

  fs.mkdirSync(outDir, { recursive: true, mode: 0o700 });

  let helpText = input.helpText;
  if (!helpText) {
    const parts: string[] = [];
    for (const suffix of [['--help'], ['get', '--help'], ['export', '--help']]) {
      try {
        const r = await runCmd(['xcrun', 'xcresulttool', ...suffix], { timeoutMs: 15_000 });
        if (r && typeof r.stdout === 'string') parts.push(r.stdout);
      } catch { /* ignore help probe failure */ }
    }
    helpText = parts.join('\n').trim() !== '' ? parts.join('\n') : 'SUBCOMMANDS:\n  test-results            test results\n  attachments            Export attachments\n';
  }
  const caps = detectXcresultToolCapabilities(helpText);

  let total = 0, passed = 0, failed = 0, skipped = 0;
  let failures: Array<ParsedFailure & { _caseInfo?: TestCaseNodeInfo }> = [];
  let legacyAttSource: Array<{ _legacyAtts?: Array<{ payloadId?: string; filename?: string }> } & ParsedFailure> = [];
  let modernUsed = false;

  if (caps.mode === 'test-results') {
    const sRes = await runCmd(caps.summaryArgv(xcresultPath), { timeoutMs: 60_000 });
    if (sRes.exitCode === 0 && sRes.stdout.trim()) {
      let summary: Record<string, unknown> | null = null;
      try {
        const parsed = JSON.parse(sRes.stdout) as unknown;
        if (isRecord(parsed)) summary = isRecord(parsed.summary) ? parsed.summary : parsed;
      } catch {
        summary = null;
      }
      if (summary) {
        modernUsed = true;
        const testsRes = await runCmd(caps.testsArgv(xcresultPath), { timeoutMs: 60_000 });
        let testCases: TestCaseNodeInfo[] = [];
        if (testsRes.exitCode === 0 && testsRes.stdout.trim()) {
          try {
            const td = JSON.parse(testsRes.stdout) as unknown;
            testCases = collectTestCaseNodes(td);
          } catch {
            testCases = [];
          }
        }
        failures = parseSummaryTestFailures(summary, testCases);
        const treeCounts = countCasesFromTree(testCases);
        total = typeof summary.totalTestCount === 'number' ? summary.totalTestCount : treeCounts.total || (failures.length > 0 ? failures.length : 0);
        passed = typeof summary.passedTests === 'number' ? summary.passedTests : treeCounts.passed;
        failed = typeof summary.failedTests === 'number' ? summary.failedTests : (failures.length || treeCounts.failed);
        skipped = typeof summary.skippedTests === 'number' ? summary.skippedTests : treeCounts.skipped;

        const attachmentsDir = path.join(outDir, 'attachments');
        await exportModernAttachments({ xcresultPath, attachmentsDir, runCmd, caps, failures });

        fs.writeFileSync(path.join(outDir, 'xcresult-summary.json'), JSON.stringify(summary, null, 2), 'utf8');
      }
    }
  }

  if (!modernUsed) {
    const capsLegacy = caps;
    let rootJson: Record<string, unknown> | null = null;
    const tryArgs = [capsLegacy.legacyGetRootArgv(xcresultPath, false), capsLegacy.legacyGetRootArgv(xcresultPath, true)];
    for (const argv of tryArgs) {
      const r = await runCmd(argv, { timeoutMs: 60_000 });
      if (r.exitCode === 0 && r.stdout.trim()) {
        try {
          const p = JSON.parse(r.stdout) as unknown;
          if (isRecord(p)) { rootJson = p; break; }
        } catch { /* try next */ }
      }
    }
    if (!rootJson) throw new MobileToolchainError(TOOLCHAIN_ERROR_CODES.XCRESULT_PARSE_FAILED, `failed to parse xcresult at ${xcresultPath}: both modern summary and legacy get returned non-JSON`);

    // Legacy graph: fetch testsRef subtrees via get --id when root has actions and no inline summaries/tests.
    const direct = walkLegacySummaries(rootJson);
    if (direct.total === 0 && Array.isArray(rootJson.actions)) {
      const refIds: string[] = [];
      const findRefs = (v: unknown) => {
        if (Array.isArray(v)) { for (const x of v) findRefs(x); return; }
        if (!isRecord(v)) return;
        for (const [k, val] of Object.entries(v)) {
          if (k === 'testsRef') {
            if (typeof val === 'string') refIds.push(val);
            else if (isRecord(val)) {
              const id = typeof val.id === 'string' ? val.id : isRecord(val._id) && typeof val._id.id === 'string' ? val._id.id : undefined;
              if (id) refIds.push(id);
            }
          } else findRefs(val);
        }
      };
      findRefs(rootJson.actions);
      let mergedTotal = 0, mergedPassed = 0, mergedFailed = 0, mergedSkipped = 0;
      const allF: typeof direct.failures = [];
      for (const rid of new Set(refIds)) {
        let sub: Record<string, unknown> | null = null;
        for (const lf of [false, true]) {
          const r = await runCmd(capsLegacy.legacyGetObjectArgv(xcresultPath, rid, lf), { timeoutMs: 60_000 });
          if (r.exitCode === 0 && r.stdout.trim()) {
            try { const p = JSON.parse(r.stdout) as unknown; if (isRecord(p)) { sub = p; break; } } catch { /* next */ }
          }
        }
        if (!sub) continue;
        const part = walkLegacySummaries(sub);
        mergedTotal += part.total;
        mergedPassed += part.passed;
        mergedFailed += part.failed;
        mergedSkipped += part.skipped;
        allF.push(...part.failures);
      }
      total = mergedTotal; passed = mergedPassed; failed = mergedFailed; skipped = mergedSkipped;
      legacyAttSource = allF;
      failures = allF.map(({ testId, name, message, file, line }) => ({
        testId, name, message: sliceUtf8Bytes(message, maxFailureBytes),
        ...(file !== undefined ? { file } : {}),
        ...(line !== undefined ? { line } : {}),
        attachments: [],
      }));
    } else {
      total = direct.total; passed = direct.passed; failed = direct.failed; skipped = direct.skipped;
      legacyAttSource = direct.failures;
      failures = direct.failures.map(({ testId, name, message, file, line }) => ({
        testId, name, message: sliceUtf8Bytes(message, maxFailureBytes),
        ...(file !== undefined ? { file } : {}),
        ...(line !== undefined ? { line } : {}),
        attachments: [],
      }));
    }

    const attachmentsDir = path.join(outDir, 'attachments');
    fs.mkdirSync(attachmentsDir, { recursive: true, mode: 0o700 });
    for (let i = 0; i < failures.length && i < legacyAttSource.length; i++) {
      const lAtts = legacyAttSource[i]._legacyAtts ?? [];
      for (let j = 0; j < lAtts.length && j < 20; j++) {
        const a = lAtts[j];
        if (!a.payloadId) continue;
        const fname = (a.filename ?? a.payloadId).replace(/[^A-Za-z0-9._-]/g, '_').slice(-80);
        const outPath = path.join(attachmentsDir, `att-${i}-${j}-${fname}`);
        for (const lg of [true, false]) {
          const r = await runCmd(capsLegacy.legacyExportObjectArgv(xcresultPath, a.payloadId, outPath, lg), { timeoutMs: 60_000 });
          if (r.exitCode === 0 && fs.existsSync(outPath)) break;
        }
        const safe = safeResolveInside(attachmentsDir, outPath);
        if (safe) failures[i].attachments.push(toArtifactFile(safe, a.filename, a.payloadId));
      }
    }
  }

  // Normalize failure message byte budget and strip helper fields for report.
  const cleanFailures: ParsedFailure[] = failures.map((f) => ({
    testId: f.testId,
    name: f.name,
    message: sliceUtf8Bytes(f.message, maxFailureBytes),
    ...(f.file !== undefined ? { file: f.file } : {}),
    ...(f.line !== undefined ? { line: f.line } : {}),
    attachments: f.attachments.slice(0, 20),
  }));

  const reportJsonPath = path.join(outDir, 'report.json');
  const fullReport = {
    total,
    passed,
    failed,
    skipped,
    failures: cleanFailures,
    reportJsonPath,
    failuresTruncated: false,
    omittedFailures: 0,
  };
  fs.writeFileSync(reportJsonPath, JSON.stringify(fullReport, null, 2), 'utf8');

  const reportPathOverhead = Buffer.byteLength(JSON.stringify({ total, passed, failed, skipped, failures: [], reportJsonPath, failuresTruncated: true, omittedFailures: cleanFailures.length }), 'utf8') + 64;
  const bounded: ParsedFailure[] = [];
  let usedBytes = reportPathOverhead;
  let truncated = false;
  for (const f of cleanFailures) {
    const entryBytes = Buffer.byteLength(JSON.stringify(f) + ',', 'utf8');
    if (usedBytes + entryBytes <= maxTotalBytes) {
      bounded.push(f);
      usedBytes += entryBytes;
      continue;
    }
    const slim: ParsedFailure = { ...f, message: sliceUtf8Bytes(f.message, 512), attachments: f.attachments.slice(0, 3) };
    const slimBytes = Buffer.byteLength(JSON.stringify(slim) + ',', 'utf8');
    if (usedBytes + slimBytes <= maxTotalBytes) {
      bounded.push(slim);
      usedBytes += slimBytes;
    }
    truncated = true;
    break;
  }

  return {
    total,
    passed,
    failed,
    skipped,
    failures: bounded,
    reportJsonPath,
    failuresTruncated: truncated,
    omittedFailures: cleanFailures.length - bounded.length,
  };
}
