import type { WebSocket } from 'ws';

export interface FrameBroadcasterOptions {
  outboundHighWaterBytes?: number | undefined;
  highWaterBytes?: number | undefined;
  maxBufferedAmountBytes?: number | undefined;
  maxQueueItems?: number | undefined;
  stringify?: ((envelope: unknown) => string) | undefined;
  onSlowConsumer?: ((info: { target: unknown; peerId?: string | undefined; reason: string; bufferedAmount?: number | undefined }) => void) | undefined;
  onPeerOffline?: ((info: { target: unknown; peerId?: string | undefined; reason: string }) => void) | undefined;
  onCleanup?: ((info: { target: unknown; peerId?: string | undefined; reason: string }) => void) | undefined;
}

export interface BroadcastResult {
  sent: number;
  dropped: number;
  encodeCount: 1;
  bytes: number;
}

interface BroadcastEntry {
  peerId?: string | undefined;
  target: unknown;
}

function toEntries(peers: unknown): BroadcastEntry[] {
  if (!peers) return [];
  if (peers instanceof Map) {
    return Array.from(peers.entries()).map(([k, v]) => ({ peerId: String(k), target: v }));
  }
  if (Array.isArray(peers)) {
    return peers.map((item) => {
      if (item && typeof item === 'object') {
        const rec = item as { peerId?: unknown; id?: unknown };
        const pid = rec.peerId ?? rec.id;
        return { target: item, ...(pid !== undefined ? { peerId: String(pid) } : {}) };
      }
      return { target: item };
    });
  }
  if (typeof (peers as { [Symbol.iterator]?: unknown })[Symbol.iterator] === 'function') {
    return Array.from(peers as Iterable<unknown>).map((item) => {
      if (item && typeof item === 'object') {
        const rec = item as { peerId?: unknown; id?: unknown };
        const pid = rec.peerId ?? rec.id;
        return { target: item, ...(pid !== undefined ? { peerId: String(pid) } : {}) };
      }
      return { target: item };
    });
  }
  if (typeof peers === 'object') {
    return Object.entries(peers as Record<string, unknown>).map(([k, v]) => ({ peerId: k, target: v }));
  }
  return [];
}

function resolveSend(target: unknown): { owner: { send: (data: Buffer) => void }; raw: Record<string, unknown> } | null {
  if (!target || typeof target !== 'object') return null;
  const t = target as Record<string, unknown>;
  if (typeof t.send === 'function') {
    return { owner: target as { send: (data: Buffer) => void }, raw: t };
  }
  const ws = (t.ws ?? t.socket) as Record<string, unknown> | undefined;
  if (ws && typeof ws.send === 'function') {
    return { owner: ws as { send: (data: Buffer) => void }, raw: ws };
  }
  return null;
}

export class FrameBroadcaster {
  readonly outboundHighWaterBytes: number;
  private readonly maxQueueItems: number | undefined;
  private readonly stringifyFn: ((envelope: unknown) => string) | undefined;
  private readonly onSlowConsumer: FrameBroadcasterOptions['onSlowConsumer'];
  private readonly onPeerOffline: FrameBroadcasterOptions['onPeerOffline'];
  private readonly onCleanup: FrameBroadcasterOptions['onCleanup'];

  constructor(options: FrameBroadcasterOptions = {}) {
    this.outboundHighWaterBytes =
      options.outboundHighWaterBytes ??
      options.highWaterBytes ??
      options.maxBufferedAmountBytes ??
      4 * 1024 * 1024;
    this.maxQueueItems = options.maxQueueItems;
    this.stringifyFn = options.stringify;
    this.onSlowConsumer = options.onSlowConsumer;
    this.onPeerOffline = options.onPeerOffline;
    this.onCleanup = options.onCleanup;
  }

  private dropSlow(entry: BroadcastEntry, reason: string, bufferedAmount: number | undefined, onPeerOfflineOverride?: (peerId: string | undefined, target: unknown) => void): void {
    const info = { target: entry.target, ...(entry.peerId !== undefined ? { peerId: entry.peerId } : {}), reason, ...(bufferedAmount !== undefined ? { bufferedAmount } : {}) };
    try {
      const t = entry.target as Record<string, unknown> | null;
      if (t && typeof t.terminate === 'function') (t.terminate as () => void).call(entry.target);
      else if (t && t.ws && typeof (t.ws as Record<string, unknown>).terminate === 'function') ((t.ws as Record<string, unknown>).terminate as () => void).call(t.ws);
      else if (t && typeof t.close === 'function') (t.close as () => void).call(entry.target);
    } catch {
      // termination best-effort; never block other subscribers
    }
    try { this.onSlowConsumer?.(info); } catch { /* ignore */ }
    try { this.onPeerOffline?.(info); } catch { /* ignore */ }
    try { this.onCleanup?.(info); } catch { /* ignore */ }
    if (onPeerOfflineOverride) {
      try { onPeerOfflineOverride(entry.peerId, entry.target); } catch { /* ignore */ }
    }
  }

  broadcast(
    peers: unknown,
    envelope: unknown,
    opts?: { onPeerOffline?: (peerId: string | undefined, target: unknown) => void; stringify?: (envelope: unknown) => string },
  ): BroadcastResult {
    // Serialize ONCE per broadcast call (never per-socket).
    const stringify = opts?.stringify ?? this.stringifyFn ?? ((v: unknown) => JSON.stringify(v));
    const text = stringify(envelope);
    const encoded: Buffer = Buffer.isBuffer(text) ? (text as Buffer) : Buffer.from(String(text), 'utf8');

    const entries = toEntries(peers);
    let sent = 0;
    let dropped = 0;

    for (const entry of entries) {
      const resolved = resolveSend(entry.target);
      if (!resolved) {
        dropped += 1;
        continue;
      }

      const tRaw = entry.target as Record<string, unknown>;
      const raw = resolved.raw;
      const bufferedAmount =
        typeof tRaw.bufferedAmount === 'number' ? tRaw.bufferedAmount
          : typeof raw.bufferedAmount === 'number' ? raw.bufferedAmount : 0;

      const queueLenCandidate = tRaw.queueLength ?? tRaw.pendingCount ?? raw.queueLength;
      const queueLen = typeof queueLenCandidate === 'number' ? queueLenCandidate : 0;
      const readyState = raw.readyState ?? tRaw.readyState;

      if (typeof readyState === 'number' && readyState !== 1) {
        this.dropSlow(entry, 'socket_not_open', bufferedAmount, opts?.onPeerOffline);
        dropped += 1;
        continue;
      }

      if (bufferedAmount > this.outboundHighWaterBytes || (this.maxQueueItems !== undefined && queueLen > this.maxQueueItems)) {
        this.dropSlow(entry, 'outbound_high_water_exceeded', bufferedAmount, opts?.onPeerOffline);
        dropped += 1;
        continue;
      }

      try {
        resolved.owner.send.call(resolved.owner, encoded);
        sent += 1;
      } catch {
        this.dropSlow(entry, 'send_threw', bufferedAmount, opts?.onPeerOffline);
        dropped += 1;
      }
    }

    return { sent, dropped, encodeCount: 1, bytes: encoded.length };
  }

  broadcastJson(peers: unknown, envelope: unknown): BroadcastResult {
    return this.broadcast(peers, envelope);
  }
}

export type SocketLike = WebSocket;

export function broadcastEncodedOnce(
  peers: unknown,
  envelope: unknown,
  options: FrameBroadcasterOptions = {},
): BroadcastResult {
  return new FrameBroadcaster(options).broadcast(peers, envelope);
}

export default FrameBroadcaster;
