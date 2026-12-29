import { XMLParser, XMLValidator } from 'fast-xml-parser';
import { MobileToolchainError, TOOLCHAIN_ERROR_CODES } from '../errors.js';

export interface JUnitFailureItem {
  name: string;
  classname: string;
  message: string;
  stackTrace: string;
  type: 'failure' | 'error';
  time?: number | undefined;
}

export interface JUnitCaseItem {
  name: string;
  classname: string;
  status: 'passed' | 'failure' | 'error' | 'skipped';
  time?: number | undefined;
}

export interface JUnitSuiteItem {
  name: string;
  tests: number;
  failures: number;
  errors: number;
  skipped: number;
}

export interface JUnitParseResult {
  total: number;
  tests: number;
  passed: number;
  failures: number;
  errors: number;
  skipped: number;
  failureCount: number;
  errorCount: number;
  failureItems: JUnitFailureItem[];
  errorItems: JUnitFailureItem[];
  cases: JUnitCaseItem[];
  suites: JUnitSuiteItem[];
}

function isRecord(v: unknown): v is Record<string, unknown> {
  return typeof v === 'object' && v !== null && !Array.isArray(v);
}

function arr(v: unknown): unknown[] {
  if (v === undefined || v === null) return [];
  return Array.isArray(v) ? v : [v];
}

function nodeText(node: unknown): string {
  if (typeof node === 'string') return node;
  if (!isRecord(node)) return '';
  const cdata = node['#cdata'];
  if (typeof cdata === 'string') return cdata;
  if (Array.isArray(cdata)) return cdata.map((x) => String(x)).join('');
  const txt = node['#text'];
  if (typeof txt === 'string') return txt;
  if (Array.isArray(txt)) return txt.map((x) => String(x)).join('');
  return '';
}

function sliceUtf8(str: string, maxBytes: number): string {
  const b = Buffer.from(str, 'utf8');
  if (b.length <= maxBytes) return b.toString('utf8');
  const s = b.subarray(0, maxBytes).toString('utf8');
  return s.endsWith('\uFFFD') ? s.slice(0, -1) : s;
}

export function parseJunitXml(xmlText: string, opts: { maxStackBytes?: number } = {}): JUnitParseResult {
  if (typeof xmlText !== 'string' || xmlText.trim() === '') {
    throw new MobileToolchainError(TOOLCHAIN_ERROR_CODES.JUNIT_PARSE_FAILED, 'empty JUnit XML input');
  }
  const validity = XMLValidator.validate(xmlText);
  if (validity !== true) {
    throw new MobileToolchainError(TOOLCHAIN_ERROR_CODES.JUNIT_PARSE_FAILED, `invalid JUnit XML: ${typeof validity === 'object' && validity.err ? validity.err.msg : 'validation failed'}`);
  }

  const parser = new XMLParser({
    ignoreAttributes: false,
    removeNSPrefix: true,
    parseTagValue: false,
    trimValues: false,
    textNodeName: '#text',
    cdataPropName: '#cdata',
    isArray: (tag: string) => tag === 'testsuite' || tag === 'testcase' || tag === 'failure' || tag === 'error' || tag === 'property',
  });
  const doc = parser.parse(xmlText) as unknown;
  if (!isRecord(doc)) throw new MobileToolchainError(TOOLCHAIN_ERROR_CODES.JUNIT_PARSE_FAILED, 'JUnit XML root is not an element');

  const maxStackBytes = opts.maxStackBytes ?? 8192;
  const rawSuites: Record<string, unknown>[] = [];
  const collectSuite = (s: unknown) => {
    if (!isRecord(s)) return;
    rawSuites.push(s);
    for (const nested of arr(s.testsuite)) collectSuite(nested);
  };

  if (doc.testsuites !== undefined) {
    for (const ts of arr(doc.testsuites)) {
      if (!isRecord(ts)) continue;
      for (const s of arr(ts.testsuite)) collectSuite(s);
      if (Array.isArray(ts.testsuite) && ts.testsuite.length === 0) continue;
      if (!('testsuite' in ts) && ('testcase' in ts || '@_name' in ts)) collectSuite(ts);
    }
  }
  if (doc.testsuite !== undefined) {
    for (const s of arr(doc.testsuite)) collectSuite(s);
  }
  if (rawSuites.length === 0 && (doc.testcase !== undefined || doc['@_name'] !== undefined)) {
    collectSuite(doc);
  }

  const failureItems: JUnitFailureItem[] = [];
  const errorItems: JUnitFailureItem[] = [];
  const cases: JUnitCaseItem[] = [];
  const suites: JUnitSuiteItem[] = [];
  let skipped = 0;
  let passed = 0;

  for (const suite of rawSuites) {
    const suiteName = typeof suite['@_name'] === 'string' ? suite['@_name'] : '';
    const tcs = arr(suite.testcase).filter(isRecord);
    const suiteStart = { failures: failureItems.length, errors: errorItems.length };
    let suiteSkipped = 0;

    for (const tc of tcs) {
      const name = typeof tc['@_name'] === 'string' ? tc['@_name'] : '';
      const classname = typeof tc['@_classname'] === 'string' && tc['@_classname'] ? tc['@_classname'] : suiteName;
      const timeNum = tc['@_time'] !== undefined && tc['@_time'] !== '' && Number.isFinite(Number(tc['@_time'])) ? Number(tc['@_time']) : undefined;
      const failures = arr(tc.failure);
      const errors = arr(tc.error);
      const skippedNode = tc.skipped;
      const isSkipped = Array.isArray(skippedNode) ? skippedNode.length > 0 : skippedNode !== undefined && skippedNode !== null;

      const baseItem = (node: unknown, type: 'failure' | 'error'): JUnitFailureItem => {
        const msg = isRecord(node) && typeof node['@_message'] === 'string' ? node['@_message'] : '';
        const body = nodeText(node);
        const stackTrace = sliceUtf8(body || msg, maxStackBytes);
        return {
          name,
          classname,
          message: sliceUtf8(msg || body.split('\n')[0] || '', 4096),
          stackTrace,
          type,
          ...(timeNum !== undefined ? { time: timeNum } : {}),
        };
      };

      for (const f of failures) {
        failureItems.push(baseItem(f, 'failure'));
      }
      for (const e of errors) {
        errorItems.push(baseItem(e, 'error'));
      }

      let status: JUnitCaseItem['status'] = 'passed';
      if (failures.length > 0) status = 'failure';
      else if (errors.length > 0) status = 'error';
      else if (isSkipped) { status = 'skipped'; skipped += 1; suiteSkipped += 1; }
      else passed += 1;

      cases.push({
        name,
        classname,
        status,
        ...(timeNum !== undefined ? { time: timeNum } : {}),
      });
    }

    suites.push({
      name: suiteName,
      tests: tcs.length,
      failures: failureItems.length - suiteStart.failures,
      errors: errorItems.length - suiteStart.errors,
      skipped: suiteSkipped,
    });
  }

  return {
    total: cases.length,
    tests: cases.length,
    passed,
    failures: failureItems.length,
    errors: errorItems.length,
    skipped,
    failureCount: failureItems.length,
    errorCount: errorItems.length,
    failureItems,
    errorItems,
    cases,
    suites,
  };
}
