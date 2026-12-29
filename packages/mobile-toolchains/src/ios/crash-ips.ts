import path from 'node:path';
import { MobileToolchainError, TOOLCHAIN_ERROR_CODES } from '../errors.js';

export interface IpsFrame {
  symbol: string | null;
  symbolLocation: number | null;
  imageOffset: number | null;
  imageIndex: number | null;
  imagePath: string | null;
  imageName: string | null;
  isAppFrame: boolean;
  display: string;
}

export interface IpsCrashSummary {
  isCrash: boolean;
  exceptionType: string | null;
  signal: string | null;
  signalNumber: number | null;
  subtype: string | null;
  codes: string | null;
  terminationReason: string | null;
  terminationNamespace: string | null;
  terminationCode: number | null;
  faultingThread: number | null;
  topFrames: IpsFrame[];
  frames: IpsFrame[];
  isAppCodeCrash: boolean;
  appFrameCount: number;
  procName: string | null;
  bundleId: string | null;
  incidentId: string | null;
  bugType: string | null;
  threadCount: number;
  metadata: Record<string, unknown>;
}

const SIGNAL_NUMBER_TO_NAME: Record<number, string> = {
  4: 'SIGILL',
  5: 'SIGTRAP',
  6: 'SIGABRT',
  7: 'SIGBUS',
  8: 'SIGFPE',
  9: 'SIGKILL',
  10: 'SIGBUS',
  11: 'SIGSEGV',
  13: 'SIGPIPE',
};
const SIGNAL_NAME_TO_NUMBER: Record<string, number> = Object.fromEntries(
  Object.entries(SIGNAL_NUMBER_TO_NAME).map(([k, v]) => [v, Number(k)]),
);

function isRecord(v: unknown): v is Record<string, unknown> {
  return typeof v === 'object' && v !== null && !Array.isArray(v);
}

interface FrameLike {
  imagePath?: string | null;
  imageName?: string | null;
  path?: string | null;
  name?: string | null;
}

function frameMatchesPrefix(f: FrameLike, prefix: string): boolean {
  if (!prefix) return false;
  const p = prefix.replace(/\/+$/, '');
  const imgPath = f.imagePath ?? f.path ?? null;
  const imgName = f.imageName ?? f.name ?? (imgPath ? path.basename(imgPath) : null);
  if (imgPath && imgPath.startsWith(p + '/')) return true;
  if (imgPath && p.endsWith('.app') && imgPath.startsWith(p)) return true;
  if (p.endsWith('.app') && imgName) {
    const baseName = path.basename(p, '.app');
    if (imgName === baseName) return true;
  }
  return false;
}

export function isAppCodeCrash(frames: readonly FrameLike[], appBundlePrefix: string | readonly string[]): boolean {
  const prefixes = Array.isArray(appBundlePrefix) ? appBundlePrefix : [appBundlePrefix];
  for (const f of frames ?? []) {
    for (const p of prefixes) {
      if (frameMatchesPrefix(f, p)) return true;
    }
  }
  return false;
}

export function parseIpsCrash(text: string, opts: { appBundlePrefix?: string; maxFrames?: number } = {}): IpsCrashSummary {
  if (typeof text !== 'string' || text.trim() === '') {
    throw new MobileToolchainError(TOOLCHAIN_ERROR_CODES.IPS_PARSE_FAILED, 'empty .ips content');
  }
  const firstNl = text.indexOf('\n');
  if (firstNl < 0) throw new MobileToolchainError(TOOLCHAIN_ERROR_CODES.IPS_PARSE_FAILED, '.ips file requires first-line metadata JSON and body JSON');

  const headerLine = text.slice(0, firstNl).trim();
  const rest = text.slice(firstNl + 1).replace(/^\s+/, '');
  let metadata: Record<string, unknown>;
  let body: Record<string, unknown>;
  try {
    const m = JSON.parse(headerLine) as unknown;
    if (!isRecord(m)) throw new Error('metadata line is not an object');
    metadata = m;
  } catch {
    throw new MobileToolchainError(TOOLCHAIN_ERROR_CODES.IPS_PARSE_FAILED, 'first line of .ips is not valid JSON metadata');
  }
  try {
    const b = JSON.parse(rest) as unknown;
    if (!isRecord(b)) throw new Error('body is not an object');
    body = b;
  } catch {
    throw new MobileToolchainError(TOOLCHAIN_ERROR_CODES.IPS_PARSE_FAILED, 'second section of .ips is not valid JSON body');
  }

  const exc = isRecord(body.exception) ? body.exception : null;
  const term = isRecord(body.termination) ? body.termination : null;
  const threads = Array.isArray(body.threads) ? body.threads.filter(isRecord) : [];
  const usedImages = Array.isArray(body.usedImages) ? body.usedImages.filter(isRecord) : [];

  const exceptionType = exc && typeof exc.type === 'string' ? exc.type : null;
  const termNamespace = term && typeof term.namespace === 'string' ? term.namespace : null;
  const termCode = term && typeof term.code === 'number' ? term.code : null;
  let signal: string | null = exc && typeof exc.signal === 'string' ? exc.signal : null;
  let signalNumber: number | null = signal && SIGNAL_NAME_TO_NUMBER[signal] !== undefined ? SIGNAL_NAME_TO_NUMBER[signal] : null;
  if (!signal && termNamespace === 'SIGNAL' && termCode !== null) {
    signal = SIGNAL_NUMBER_TO_NAME[termCode] ?? null;
    signalNumber = termCode;
  }

  const termReasonParts: string[] = [];
  if (term && typeof term.indicator === 'string' && term.indicator) termReasonParts.push(term.indicator);
  if (term && typeof term.namespace === 'string' && term.namespace) termReasonParts.push(`namespace=${term.namespace}`);
  if (term && typeof term.code === 'number') termReasonParts.push(`code=${term.code}`);
  if (exc && typeof exc.message === 'string' && exc.message) termReasonParts.push(exc.message);
  const terminationReason = termReasonParts.length > 0 ? termReasonParts.join(' ') : null;

  const procPath = typeof body.procPath === 'string' ? body.procPath : null;
  const derivedPrefix = (() => {
    if (opts.appBundlePrefix) return opts.appBundlePrefix;
    if (procPath && procPath.includes('.app')) return procPath.slice(0, procPath.indexOf('.app') + 4);
    return '';
  })();

  let faultingIdx: number | null = typeof body.faultingThread === 'number' && Number.isInteger(body.faultingThread) ? body.faultingThread : null;
  if (faultingIdx === null || faultingIdx < 0 || faultingIdx >= threads.length) {
    const trigIdx = threads.findIndex((t) => t.triggered === true);
    faultingIdx = trigIdx >= 0 ? trigIdx : (threads.length > 0 ? 0 : null);
  }

  const rawFrames = faultingIdx !== null && isRecord(threads[faultingIdx]) && Array.isArray(threads[faultingIdx].frames)
    ? (threads[faultingIdx].frames as unknown[]).filter(isRecord)
    : [];
  const maxFrames = Math.max(1, opts.maxFrames ?? 64);
  const frames: IpsFrame[] = rawFrames.slice(0, maxFrames).map((f) => {
    const imageIndex = typeof f.imageIndex === 'number' ? f.imageIndex : null;
    const img = imageIndex !== null && usedImages[imageIndex] ? usedImages[imageIndex] : null;
    const imagePath = img && typeof img.path === 'string' ? img.path : null;
    const imageName = img && typeof img.name === 'string'
      ? img.name
      : imagePath
        ? path.basename(imagePath)
        : null;
    const imageOffset = typeof f.imageOffset === 'number' ? f.imageOffset : null;
    const symbolLocation = typeof f.symbolLocation === 'number' ? f.symbolLocation : null;
    const symbol = typeof f.symbol === 'string' && f.symbol.length > 0
      ? f.symbol
      : `${imageName ?? 'unknown'} + ${imageOffset ?? 0}`;
    const frameLike = { imagePath, imageName };
    return {
      symbol,
      symbolLocation,
      imageOffset,
      imageIndex,
      imagePath,
      imageName,
      isAppFrame: derivedPrefix ? frameMatchesPrefix(frameLike, derivedPrefix) : false,
      display: symbolLocation !== null ? `${symbol} + ${symbolLocation}` : symbol,
    };
  });

  const isApp = derivedPrefix ? isAppCodeCrash(frames, derivedPrefix) : frames.some((f) => f.isAppFrame);
  const isCrash = exceptionType !== null || (termNamespace === 'SIGNAL') || Boolean(signal);
  const bundleInfo = isRecord(body.bundleInfo) ? body.bundleInfo : null;
  const bundleId = bundleInfo && typeof bundleInfo.CFBundleIdentifier === 'string'
    ? bundleInfo.CFBundleIdentifier
    : typeof metadata.bundleID === 'string'
      ? metadata.bundleID
      : null;
  const incidentId = typeof body.incident === 'string'
    ? body.incident
    : typeof metadata.incident_id === 'string'
      ? metadata.incident_id
      : null;

  return {
    isCrash,
    exceptionType,
    signal,
    signalNumber,
    subtype: exc && typeof exc.subtype === 'string' ? exc.subtype : null,
    codes: exc && typeof exc.codes === 'string' ? exc.codes : null,
    terminationReason,
    terminationNamespace: termNamespace,
    terminationCode: termCode,
    faultingThread: faultingIdx,
    topFrames: frames.slice(0, 10),
    frames,
    isAppCodeCrash: isApp,
    appFrameCount: frames.filter((f) => f.isAppFrame).length,
    procName: typeof body.procName === 'string' ? body.procName : typeof metadata.app_name === 'string' ? metadata.app_name : null,
    bundleId,
    incidentId,
    bugType: typeof metadata.bug_type === 'string' ? metadata.bug_type : null,
    threadCount: threads.length,
    metadata,
  };
}
