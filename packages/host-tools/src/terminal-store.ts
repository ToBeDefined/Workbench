import type { ChildProcess } from 'node:child_process';

/**
 * Byte-bounded tail ring buffer. Truncation drops oldest bytes and never splits a multi-byte UTF-8 codepoint
 * at the retained window start (skips UTF-8 continuation bytes 10xxxxxx).
 */
export class TerminalByteRingBuffer {
  private chunks: Buffer[] = [];
  private retainedBytes = 0;
  private totalBytes = 0;
  readonly byteLimit: number;

  constructor(byteLimit: number) {
    this.byteLimit = Math.max(1, Math.floor(byteLimit));
  }

  append(chunk: Buffer | string): void {
    const b = typeof chunk === 'string' ? Buffer.from(chunk, 'utf8') : chunk;
    if (b.length === 0) return;
    this.chunks.push(b);
    this.retainedBytes += b.length;
    this.totalBytes += b.length;

    while (this.chunks.length > 1 && this.retainedBytes - this.chunks[0]!.length >= this.byteLimit) {
      const removed = this.chunks.shift()!;
      this.retainedBytes -= removed.length;
    }
    if (this.retainedBytes > this.byteLimit) {
      const first = this.chunks[0]!;
      let cut = this.retainedBytes - this.byteLimit;
      while (cut < first.length && (first[cut]! & 0xc0) === 0x80) cut += 1;
      this.chunks[0] = cut >= first.length ? Buffer.alloc(0) : first.subarray(cut);
      this.retainedBytes = this.chunks[0]!.length;
    }
  }

  snapshot(): { output: string; truncated: boolean; totalBytes: number; retainedBytes: number } {
    const buf = Buffer.concat(this.chunks, this.retainedBytes);
    return {
      output: buf.toString('utf8'),
      truncated: this.totalBytes > this.retainedBytes,
      totalBytes: this.totalBytes,
      retainedBytes: this.retainedBytes,
    };
  }
}

export type TerminalState = 'running' | 'exited' | 'killed' | 'released' | 'spawn_error';

export interface TerminalRecord {
  terminalId: string;
  sessionId: string;
  cwd: string;
  command: string;
  args: string[];
  pid: number;
  pgid: number;
  child: ChildProcess;
  ring: TerminalByteRingBuffer;
  state: TerminalState;
  exitCode: number | null;
  signal: string | null;
  released: boolean;
  createdAt: number;
  exitedAt: number | null;
  exitListeners: Set<() => void>;
  releaseListeners: Set<() => void>;
}

export class TerminalStore {
  private readonly records = new Map<string, TerminalRecord>();

  get size(): number {
    return this.records.size;
  }

  add(record: TerminalRecord): void {
    this.records.set(record.terminalId, record);
  }

  get(terminalId: string): TerminalRecord | undefined {
    return this.records.get(terminalId);
  }

  getForSession(terminalId: string, sessionId: string): TerminalRecord | undefined {
    const r = this.records.get(terminalId);
    return r && r.sessionId === sessionId ? r : undefined;
  }

  remove(terminalId: string): void {
    this.records.delete(terminalId);
  }

  markExited(terminalId: string, state: 'exited' | 'killed' | 'spawn_error', exitCode: number | null, signal: string | null, now: number): void {
    const r = this.records.get(terminalId);
    if (!r || r.exitedAt !== null) return;
    if (!r.released) r.state = state;
    r.exitCode = exitCode;
    r.signal = signal;
    r.exitedAt = now;
    for (const fn of r.exitListeners) {
      try { fn(); } catch {}
    }
  }

  markReleased(terminalId: string): void {
    const r = this.records.get(terminalId);
    if (!r) return;
    r.released = true;
    r.state = 'released';
    for (const fn of r.releaseListeners) {
      try { fn(); } catch {}
    }
  }

  listForSession(sessionId: string): TerminalRecord[] {
    return [...this.records.values()].filter((r) => r.sessionId === sessionId);
  }

  runningForSession(sessionId: string): TerminalRecord[] {
    return this.listForSession(sessionId).filter((r) => !r.released && r.exitedAt === null);
  }

  countUnreleased(sessionId?: string): number {
    let n = 0;
    for (const r of this.records.values()) {
      if (r.released) continue;
      if (sessionId !== undefined && r.sessionId !== sessionId) continue;
      n += 1;
    }
    return n;
  }
}
