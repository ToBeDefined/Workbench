import fs from 'node:fs';

export type WireDirection = 'in' | 'out' | 'unknown';

export interface WireRecord {
  index: number;
  lineNumber: number;
  dir: WireDirection;
  t?: number;
  message: Record<string, unknown>;
  raw: string;
  pairedRequestMethod?: string;
}

export interface WireReplayBreakpoint {
  index?: number;
  method?: string;
  id?: string | number;
  dir?: WireDirection;
  delayMs: number;
}

export interface WireReplayOptions {
  defaultDelayMs?: number;
  preserveTimestamps?: boolean;
  speed?: number;
  defaultDirForRaw?: WireDirection;
  breakpoints?: WireReplayBreakpoint[];
  sleep?: (ms: number) => Promise<void>;
}

export interface WireMatchResult {
  response: Record<string, unknown> | undefined;
  matchedBy: 'id' | 'method' | 'none';
  requestId?: string | number;
  method?: string;
  recordIndex?: number;
  delayMsApplied: number;
}

export interface WireReplayTarget {
  onMessage?(message: Record<string, unknown>): unknown;
  receive?(message: Record<string, unknown>): unknown;
  handleFrame?(message: Record<string, unknown>): unknown;
  push?(message: Record<string, unknown>): unknown;
}

export function isPlainRecord(v: unknown): v is Record<string, unknown> {
  return typeof v === 'object' && v !== null && !Array.isArray(v);
}

function normalizeDir(raw: unknown, fallback: WireDirection): WireDirection {
  if (typeof raw !== 'string') return fallback;
  const d = raw.toLowerCase();
  if (d === 'in' || d === 'recv' || d === 'receive' || d === 'incoming' || d === 'agent->client' || d === 'agent->host' || d === 'stdout') return 'in';
  if (d === 'out' || d === 'send' || d === 'sent' || d === 'outgoing' || d === 'client->agent' || d === 'host->agent' || d === 'stdin') return 'out';
  return fallback;
}

export function parseWireJsonl(text: string, options: Pick<WireReplayOptions, 'defaultDirForRaw'> = {}): WireRecord[] {
  const fallbackDir = options.defaultDirForRaw ?? 'unknown';
  const lines = text.split(/\r?\n/);
  const out: WireRecord[] = [];
  const pendingRequestsById = new Map<string, string>();

  for (let i = 0; i < lines.length; i++) {
    const trimmed = lines[i]!.trim();
    if (!trimmed) continue;
    const parsed: unknown = JSON.parse(trimmed);
    if (!isPlainRecord(parsed)) {
      throw new Error(`wire-replay: line ${i + 1} is not a JSON object`);
    }

    let dir: WireDirection = fallbackDir;
    let t: number | undefined;
    let message: Record<string, unknown> = parsed;

    const hasWrapperDir = 'dir' in parsed || 'direction' in parsed;
    if (hasWrapperDir || isPlainRecord(parsed.frame) || isPlainRecord(parsed.message) && typeof parsed.type !== 'string') {
      if ('dir' in parsed) dir = normalizeDir(parsed.dir, fallbackDir);
      else if ('direction' in parsed) dir = normalizeDir(parsed.direction, fallbackDir);
      if (typeof parsed.t === 'number') t = parsed.t;
      else if (typeof parsed.ts === 'number') t = parsed.ts;
      if (isPlainRecord(parsed.frame)) message = parsed.frame;
      else if (isPlainRecord(parsed.message)) message = parsed.message;
      else if (typeof parsed.line === 'string') message = JSON.parse(parsed.line) as Record<string, unknown>;
      else if (!hasWrapperDir) message = parsed;
    }

    const rec: WireRecord = {
      index: out.length,
      lineNumber: i + 1,
      dir,
      ...(t !== undefined ? { t } : {}),
      message,
      raw: JSON.stringify(message),
    };

    const method = typeof message.method === 'string' ? message.method : undefined;
    const id = typeof message.id === 'string' || typeof message.id === 'number' ? message.id : undefined;

    if (method !== undefined && id !== undefined && dir !== 'in') {
      pendingRequestsById.set(String(id), method);
    } else if (method === undefined && id !== undefined && ('result' in message || 'error' in message || dir === 'in')) {
      const paired = pendingRequestsById.get(String(id));
      if (paired !== undefined) {
        rec.pairedRequestMethod = paired;
        pendingRequestsById.delete(String(id));
      }
    }
    out.push(rec);
  }
  return out;
}

export function loadWireJsonl(filePath: string, options: Pick<WireReplayOptions, 'defaultDirForRaw'> = {}): WireRecord[] {
  return parseWireJsonl(fs.readFileSync(filePath, 'utf8'), options);
}

function defaultSleep(ms: number): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

export type WireSource = string | WireRecord[];

export function resolveWireSource(source: WireSource, options: Pick<WireReplayOptions, 'defaultDirForRaw'> = {}): WireRecord[] {
  if (Array.isArray(source)) return source.map((r, i) => ({ ...r, index: i }));
  if (source.includes('\n')) return parseWireJsonl(source, options);
  return loadWireJsonl(source, options);
}

function isResponseMessage(msg: Record<string, unknown>): boolean {
  return msg.method === undefined && ('result' in msg || 'error' in msg || 'id' in msg);
}

export class WireReplayer {
  readonly records: WireRecord[];
  readonly options: WireReplayOptions;
  private readonly usedResponseIndices = new Set<number>();
  private incomingCursor = 0;
  private responseCursor = 0;
  private lastPumpedT: number | undefined;
  private readonly sleepFn: (ms: number) => Promise<void>;

  constructor(source: WireSource, options: WireReplayOptions = {}) {
    this.records = resolveWireSource(source, options);
    this.options = options;
    this.sleepFn = options.sleep ?? defaultSleep;
  }

  reset(): void {
    this.usedResponseIndices.clear();
    this.incomingCursor = 0;
    this.responseCursor = 0;
    this.lastPumpedT = undefined;
  }

  breakpointDelayFor(rec: WireRecord): number {
    let delay = 0;
    for (const bp of this.options.breakpoints ?? []) {
      if (bp.index !== undefined && bp.index !== rec.index) continue;
      if (bp.dir !== undefined && bp.dir !== rec.dir) continue;
      if (bp.method !== undefined) { const m = typeof rec.message.method === 'string' ? rec.message.method : rec.pairedRequestMethod; if (m !== bp.method) continue; }
      if (bp.id !== undefined && rec.message.id !== bp.id) continue;
      delay += Math.max(0, bp.delayMs);
    }
    return delay;
  }

  private async applyDelay(rec: WireRecord, extraBaseMs = 0): Promise<number> {
    let ms = (this.options.defaultDelayMs ?? 0) + extraBaseMs + this.breakpointDelayFor(rec);
    if (this.options.preserveTimestamps && rec.t !== undefined && this.lastPumpedT !== undefined && this.lastPumpedT !== rec.t) {
      const speed = this.options.speed && this.options.speed > 0 ? this.options.speed : 1;
      ms += Math.max(0, (rec.t - this.lastPumpedT) / speed);
    }
    if (rec.t !== undefined) this.lastPumpedT = rec.t;
    ms = Math.round(ms);
    if (ms > 0) await this.sleepFn(ms);
    return ms;
  }

  peekIncoming(): WireRecord | undefined {
    for (let i = this.incomingCursor; i < this.records.length; i++) {
      if (this.records[i]!.dir !== 'out') return this.records[i];
    }
    return undefined;
  }

  async nextIncoming(): Promise<WireRecord | undefined> {
    while (this.incomingCursor < this.records.length) {
      const rec = this.records[this.incomingCursor++]!;
      if (rec.dir === 'out') continue;
      await this.applyDelay(rec);
      return rec;
    }
    return undefined;
  }

  async handleOutgoing(request: unknown): Promise<WireMatchResult> {
    const msg = isPlainRecord(request) ? request : {};
    const method = typeof msg.method === 'string' ? msg.method : undefined;
    const id = typeof msg.id === 'string' || typeof msg.id === 'number' ? msg.id : undefined;

    let matchIdx = -1;
    let matchedBy: 'id' | 'method' | 'none' = 'none';

    if (id !== undefined) {
      for (let i = 0; i < this.records.length; i++) {
        if (this.usedResponseIndices.has(i)) continue;
        const rec = this.records[i]!;
        if (rec.dir === 'out') continue;
        if (isResponseMessage(rec.message) && rec.message.id === id) {
          matchIdx = i;
          matchedBy = 'id';
          break;
        }
      }
    }

    if (matchIdx === -1 && method !== undefined) {
      for (let i = Math.max(0, this.responseCursor); i < this.records.length; i++) {
        if (this.usedResponseIndices.has(i)) continue;
        const rec = this.records[i]!;
        if (rec.dir === 'out') continue;
        if (!isResponseMessage(rec.message) && rec.message.method !== method) continue;
        if (isResponseMessage(rec.message) && rec.pairedRequestMethod !== undefined && rec.pairedRequestMethod !== method) continue;
        if (isResponseMessage(rec.message) && rec.pairedRequestMethod === undefined) {
          // Unpaired response in fixture: allow method fallback only if no method-matched response exists later? Keep strict below.
          continue;
        }
        if (rec.message.method === method || rec.pairedRequestMethod === method) {
          matchIdx = i;
          matchedBy = 'method';
          break;
        }
      }
      // Second pass for method fallback: unpaired responses when method known from request sequence
      if (matchIdx === -1) {
        for (let i = 0; i < this.records.length; i++) {
          if (this.usedResponseIndices.has(i)) continue;
          const rec = this.records[i]!;
          if (rec.dir === 'out') continue;
          if (isResponseMessage(rec.message) && rec.pairedRequestMethod === method) {
            matchIdx = i;
            matchedBy = 'method';
            break;
          }
        }
      }
    }

    if (matchIdx === -1) {
      return {
        response: undefined,
        matchedBy: 'none',
        ...(id !== undefined ? { requestId: id } : {}),
        ...(method !== undefined ? { method } : {}),
        delayMsApplied: 0,
      };
    }

    const rec = this.records[matchIdx]!;
    this.usedResponseIndices.add(matchIdx);
    this.responseCursor = Math.max(this.responseCursor, matchIdx + 1);
    const delayMsApplied = await this.applyDelay(rec);
    return {
      response: rec.message,
      matchedBy,
      ...(id !== undefined ? { requestId: id } : {}),
      ...(method !== undefined ? { method } : {}),
      recordIndex: rec.index,
      delayMsApplied,
    };
  }

  async pumpIncomingTo(target: WireReplayTarget | ((message: Record<string, unknown>) => unknown), opts: { maxMessages?: number } = {}): Promise<number> {
    const max = opts.maxMessages ?? Number.POSITIVE_INFINITY;
    let count = 0;
    while (count < max) {
      const rec = await this.nextIncoming();
      if (!rec) break;
      if (typeof target === 'function') {
        await target(rec.message);
      } else if (target.onMessage) {
        await target.onMessage(rec.message);
      } else if (target.receive) {
        await target.receive(rec.message);
      } else if (target.handleFrame) {
        await target.handleFrame(rec.message);
      } else if (target.push) {
        await target.push(rec.message);
      } else {
        throw new Error('WireReplayer target has no supported message callback (onMessage/receive/handleFrame/push)');
      }
      count += 1;
    }
    return count;
  }

  get remainingIncomingCount(): number {
    let n = 0;
    for (let i = this.incomingCursor; i < this.records.length; i++) {
      if (this.records[i]!.dir !== 'out') n += 1;
    }
    return n;
  }
}

export function createWireReplayer(source: WireSource, options: WireReplayOptions = {}): WireReplayer {
  return new WireReplayer(source, options);
}

export async function replayResponsesToClient(
  source: WireSource,
  client: WireReplayTarget | ((message: Record<string, unknown>) => unknown),
  requests: readonly unknown[],
  options: WireReplayOptions = {},
): Promise<WireMatchResult[]> {
  const replayer = new WireReplayer(source, options);
  const deliver = async (m: Record<string, unknown>) => {
    if (typeof client === 'function') await client(m);
    else if (client.onMessage) await client.onMessage(m);
    else if (client.receive) await client.receive(m);
    else if (client.handleFrame) await client.handleFrame(m);
    else if (client.push) await client.push(m);
  };

  const results: WireMatchResult[] = [];
  for (const req of requests) {
    const res = await replayer.handleOutgoing(req);
    results.push(res);
    if (res.response) await deliver(res.response);
  }
  return results;
}
