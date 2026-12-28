import type { DatabaseSync } from 'node:sqlite';
import type { ArtifactStore } from '@wb/artifacts/cas';
import {
  DeliveryRepo,
  appendDeliveryMarker,
  markerTokenForDeliveryId,
  sha256HexText,
  type DeliveryCapsuleMeta,
  type DeliveryRecord,
} from './delivery-repo.js';

export interface PrepareDeliveryInput {
  threadId: string;
  bindingId: string;
  logicalTurnKey: string;
  payloadText: string;
  deliveryId?: string;
  capsuleMeta?: DeliveryCapsuleMeta;
  eventFromSeq?: number;
  eventToSeq?: number;
  constraintVersion?: number;
}

export interface PreparedDelivery {
  delivery: DeliveryRecord;
  deliveryId: string;
  marker: string;
  textWithMarker: string;
  logicalTurnKey: string;
  created: boolean;
}

export interface DeliverySendResult {
  delivery: DeliveryRecord;
  status: DeliveryRecord['status'];
  sent: boolean;
  ack?: unknown;
  error?: string;
}

export class DeliveryStateError extends Error {
  readonly code: string;
  readonly reasonCode: string;
  constructor(message: string, code = 'INVALID_INPUT', reasonCode = 'delivery_state_invalid') {
    super(message);
    this.name = 'DeliveryStateError';
    this.code = code;
    this.reasonCode = reasonCode;
  }
}

const VALID_TRANSITIONS: Record<DeliveryRecord['status'], readonly DeliveryRecord['status'][]> = {
  prepared: ['sent_awaiting_ack', 'uncertain', 'superseded'],
  sent_awaiting_ack: ['sent_awaiting_ack', 'delivered', 'uncertain', 'superseded'],
  delivered: ['delivered'], // terminal (idempotent)
  uncertain: ['sent_awaiting_ack', 'delivered', 'uncertain', 'superseded'],
  superseded: ['superseded'], // terminal
};

export function isDeliveryTransitionAllowed(from: DeliveryRecord['status'], to: DeliveryRecord['status']): boolean {
  return VALID_TRANSITIONS[from].includes(to);
}

export interface DeliveryMachineOptions {
  now?: () => number;
}

export class DeliveryMachine {
  readonly repo: DeliveryRepo;

  constructor(repo: DeliveryRepo, _options: DeliveryMachineOptions = {}) {
    this.repo = repo;
  }

  /**
   * Idempotent prepare keyed by logicalTurnKey UNIQUE. Computes marker `wb-delivery:<deliveryId>` and appends
   * invisible HTML comment `<!-- wb-delivery:<deliveryId> -->` to payload. Persists prepared row (never resets
   * an existing row's status).
   */
  async prepareDelivery(input: PrepareDeliveryInput): Promise<PreparedDelivery> {
    if (!input.threadId || !input.bindingId || !input.logicalTurnKey) {
      throw new DeliveryStateError('threadId, bindingId and logicalTurnKey are required');
    }
    if (typeof input.payloadText !== 'string') {
      throw new DeliveryStateError('payloadText must be a string');
    }

    const existing = this.repo.getByLogicalTurnKey(input.logicalTurnKey);
    if (existing) {
      const storedText = await this.repo.loadPayloadText(existing);
      const textWithMarker = storedText ?? appendDeliveryMarker(input.payloadText, existing.marker);
      this.repo.cacheText(existing.deliveryId, textWithMarker);
      return {
        delivery: existing,
        deliveryId: existing.deliveryId,
        marker: existing.marker,
        textWithMarker,
        logicalTurnKey: existing.logicalTurnKey,
        created: false,
      };
    }

    const deliveryId = input.deliveryId ?? `dlv_${sha256HexText(`${input.threadId}\u0000${input.logicalTurnKey}`).slice(0, 24)}`;
    const marker = markerTokenForDeliveryId(deliveryId);
    const textWithMarker = appendDeliveryMarker(input.payloadText, marker);
    const payloadHash = sha256HexText(textWithMarker);
    const capsuleMeta = input.capsuleMeta ?? {};

    // Persist full payload text to CAS/cache BEFORE inserting prepared row so payload_hash is resolvable
    await this.repo.persistText(deliveryId, textWithMarker);

    const delivery = this.repo.prepareRecord({
      threadId: input.threadId,
      bindingId: input.bindingId,
      logicalTurnKey: input.logicalTurnKey,
      deliveryId,
      marker,
      payloadHash,
      capsuleHash: capsuleMeta.capsuleHash ?? sha256HexText(JSON.stringify(capsuleMeta)),
      eventFromSeq: input.eventFromSeq ?? capsuleMeta.eventFromSeq ?? 0,
      eventToSeq: input.eventToSeq ?? capsuleMeta.eventToSeq ?? 0,
      constraintVersion: input.constraintVersion ?? capsuleMeta.constraintVersion ?? 0,
    });

    this.repo.cacheText(deliveryId, textWithMarker);
    return {
      delivery,
      deliveryId: delivery.deliveryId,
      marker: delivery.marker,
      textWithMarker,
      logicalTurnKey: delivery.logicalTurnKey,
      created: delivery.status === 'prepared',
    };
  }

  /** Atomically transitions prepared/uncertain -> sent_awaiting_ack in DB BEFORE driver.send is invoked. */
  markSentAwaitingAck(deliveryId: string): DeliveryRecord {
    const cur = this.repo.getById(deliveryId);
    if (!cur) throw new DeliveryStateError(`delivery ${deliveryId} not found`, 'NOT_FOUND');
    if (!isDeliveryTransitionAllowed(cur.status, 'sent_awaiting_ack')) {
      throw new DeliveryStateError(`cannot transition delivery ${deliveryId} from ${cur.status} to sent_awaiting_ack`, 'POLICY_DENIED', 'delivery_terminal_or_invalid_transition');
    }
    const res = this.repo.updateStatusCas(deliveryId, 'sent_awaiting_ack', {
      allowedFrom: ['prepared', 'uncertain', 'sent_awaiting_ack'],
      lastError: null,
    });
    if (!res.updated || !res.record) {
      throw new DeliveryStateError(`concurrent status change prevented transition to sent_awaiting_ack for ${deliveryId}`, 'VERSION_CONFLICT');
    }
    return res.record;
  }

  /**
   * Persists sent_awaiting_ack before send, then calls driverHandle.send once. If send throws or outcome is
   * uncertain, marks delivery uncertain (never silently retries automatically).
   */
  async sendPreparedDelivery(input: { deliveryId: string; driverHandle: { send: (prompt: { text: string; localPromptId: string; [k: string]: unknown }, signal?: AbortSignal) => Promise<unknown> }; signal?: AbortSignal; textWithMarker?: string }): Promise<DeliverySendResult> {
    const before = this.markSentAwaitingAck(input.deliveryId);
    const text = input.textWithMarker ?? (await this.repo.loadPayloadText(before));
    if (!text) {
      this.markUncertain(input.deliveryId, 'payload_text_unavailable');
      throw new DeliveryStateError(`payload text unavailable for delivery ${input.deliveryId}`, 'INTERNAL_ERROR');
    }

    try {
      const ack = await input.driverHandle.send(
        { text, localPromptId: before.deliveryId, logicalTurnKey: before.logicalTurnKey },
        input.signal,
      );
      const after = this.repo.getById(input.deliveryId)!;
      return { delivery: after, status: after.status, sent: true, ...(ack !== undefined ? { ack } : {}) };
    } catch (err) {
      const msg = err instanceof Error ? err.message.slice(0, 500) : String(err);
      const rec = this.markUncertain(input.deliveryId, msg);
      return { delivery: rec, status: rec.status, sent: true, error: msg };
    }
  }

  /** Marks delivered AND advances session_bindings.last_delivered_event_seq monotonically (MAX, never backwards). */
  confirmDelivery(deliveryId: string, opts: { eventSeq?: number } = {}): DeliveryRecord {
    const cur = this.repo.getById(deliveryId);
    if (!cur) throw new DeliveryStateError(`delivery ${deliveryId} not found`, 'NOT_FOUND');
    if (cur.status === 'superseded') return cur; // terminal superseded never resurrected by stale ack
    const targetSeq = Math.max(cur.eventToSeq, opts.eventSeq ?? 0, cur.eventFromSeq);
    const { record } = this.repo.markDeliveredAtomic(deliveryId, targetSeq);
    return record;
  }

  markUncertain(deliveryId: string, lastError?: string): DeliveryRecord {
    const res = this.repo.updateStatusCas(deliveryId, 'uncertain', {
      allowedFrom: ['prepared', 'sent_awaiting_ack', 'uncertain'],
      ...(lastError !== undefined ? { lastError: lastError.slice(0, 1_000) } : {}),
    });
    if (!res.record) throw new DeliveryStateError(`delivery ${deliveryId} not found`, 'NOT_FOUND');
    return res.record;
  }

  supersedeDelivery(deliveryId: string, reason?: string): DeliveryRecord {
    const res = this.repo.updateStatusCas(deliveryId, 'superseded', {
      allowedFrom: ['prepared', 'sent_awaiting_ack', 'uncertain'],
      ...(reason !== undefined ? { lastError: reason.slice(0, 1_000) } : {}),
    });
    if (!res.record) throw new DeliveryStateError(`delivery ${deliveryId} not found`, 'NOT_FOUND');
    return res.record;
  }

  /** Feeds a RuntimeEvent / transcript event into pending delivery confirmation (marker match on user/message events). */
  observeRuntimeEvent(deliveryId: string, event: Record<string, unknown>): DeliveryRecord | undefined {
    const rec = this.repo.getById(deliveryId);
    if (!rec || rec.status === 'delivered' || rec.status === 'superseded') return rec;
    const type = typeof event.type === 'string' ? event.type : '';
    let text = '';
    if (typeof event.text === 'string') text = event.text;
    else if (typeof event.content === 'string') text = event.content;
    else if (Array.isArray(event.blocks)) text = event.blocks.map((b) => (b && typeof b === 'object' && 'text' in b ? String((b as { text?: unknown }).text ?? '') : '')).join('');
    else if (event.message && typeof event.message === 'object' && typeof (event.message as Record<string, unknown>).text === 'string') text = (event.message as { text: string }).text;

    const seq = typeof event.nativeSeq === 'number' ? event.nativeSeq : undefined;
    if (text.includes(rec.marker) && (type.includes('message') || type === 'session_settled' || type === '')) {
      return this.confirmDelivery(deliveryId, seq !== undefined ? { eventSeq: seq } : {});
    }
    if (type === 'session_settled' && rec.status === 'sent_awaiting_ack' && rec.eventToSeq > 0) {
      return this.confirmDelivery(deliveryId, { eventSeq: rec.eventToSeq });
    }
    return rec;
  }
}

/** Standalone helper matching card interface `prepareDelivery({threadId, bindingId, logicalTurnKey, payloadText, capsuleMeta}, deps)`. */
export async function prepareDelivery(
  input: PrepareDeliveryInput & { db?: DatabaseSync; artifactStore?: ArtifactStore; repo?: DeliveryRepo; now?: () => number },
  deps?: { db?: DatabaseSync; artifactStore?: ArtifactStore; repo?: DeliveryRepo; now?: () => number },
): Promise<PreparedDelivery> {
  const db = deps?.db ?? input.db;
  const repo = deps?.repo ?? input.repo ?? (db ? new DeliveryRepo(db, {
    ...(deps?.artifactStore ?? input.artifactStore ? { artifactStore: (deps?.artifactStore ?? input.artifactStore)! } : {}),
    ...(deps?.now ?? input.now ? { now: (deps?.now ?? input.now)! } : {}),
  }) : undefined);
  if (!repo) throw new DeliveryStateError('prepareDelivery standalone helper requires db or repo in options/deps');
  const machine = new DeliveryMachine(repo, deps?.now || input.now ? { now: (deps?.now ?? input.now)! } : {});
  return machine.prepareDelivery(input);
}
