import type { DatabaseSync } from 'node:sqlite';
import type { ArtifactStore } from '@wb/artifacts/cas';
import {
  DeliveryRepo,
  type DeliveryRecord,
  type DeliveryStatus,
} from './delivery-repo.js';
import { DeliveryMachine } from './delivery-machine.js';

export interface DriverMessagePageLike {
  messages: Array<Record<string, unknown>>;
  nextCursor?: string;
  hasMore: boolean;
}

export interface ReconcileDriverHandleLike {
  send: (input: { text: string; localPromptId?: string; [k: string]: unknown }, signal?: AbortSignal) => Promise<unknown>;
  readMessages?: (cursor?: string, limit?: number) => Promise<DriverMessagePageLike>;
  subscribe?: (afterNativeSeq?: number) => AsyncIterable<Record<string, unknown>>;
  isIdle?: () => boolean | Promise<boolean>;
  isTurnActive?: () => boolean | Promise<boolean>;
}

export interface DeliveryReconcileItem {
  deliveryId: string;
  logicalTurnKey: string;
  action: 'already_delivered' | 'resend' | 'resume_subscription' | 'recreate_native_session';
  status: DeliveryStatus;
  resent: boolean;
  foundMarker: boolean;
}

export interface ReconcilePendingResult {
  bindingId: string;
  action: 'none' | 'resume_subscription' | 'resend' | 'recreate_native_session';
  perDelivery: DeliveryReconcileItem[];
  confirmedCount: number;
  resentCount: number;
  recreateCount: number;
  lastDeliveredEventSeq: number;
  message?: string;
}

export interface ReconcilePendingInput {
  bindingId: string;
  driverHandle: ReconcileDriverHandleLike;
  repo?: DeliveryRepo;
  machine?: DeliveryMachine;
  db?: DatabaseSync;
  artifactStore?: ArtifactStore;
  now?: () => number;
  isIdle?: () => boolean | Promise<boolean>;
  controlledLoadProbe?: (opts: { bindingId: string; marker: string }) => Promise<{ found: boolean; eventSeq?: number } | null>;
  signal?: AbortSignal;
  maxPages?: number;
  pageSize?: number;
}

function messageText(m: Record<string, unknown>): string {
  const parts: string[] = [];
  if (typeof m.text === 'string') parts.push(m.text);
  const c = m.content;
  if (typeof c === 'string') parts.push(c);
  else if (Array.isArray(c)) {
    for (const b of c) {
      if (typeof b === 'string') parts.push(b);
      else if (b && typeof b === 'object' && typeof (b as { text?: unknown }).text === 'string') parts.push((b as { text: string }).text);
    }
  }
  if (parts.length === 0) {
    try { parts.push(JSON.stringify(m.content ?? m)); } catch {}
  }
  return parts.join('\n');
}

async function resolveSessionIdle(input: ReconcilePendingInput): Promise<boolean> {
  if (input.isIdle) return Boolean(await input.isIdle());
  const dh = input.driverHandle;
  if (typeof dh.isIdle === 'function') return Boolean(await dh.isIdle());
  if (typeof dh.isTurnActive === 'function') return !(await dh.isTurnActive());
  return true;
}

async function readAllMarkerTexts(handle: ReconcileDriverHandleLike, maxPages: number, pageSize: number): Promise<{ complete: boolean; texts: string[]; lastNativeSeq: number }> {
  const texts: string[] = [];
  let cursor: string | undefined = undefined;
  let lastNativeSeq = 0;
  let pages = 0;
  while (pages < maxPages) {
    pages += 1;
    const page = await handle.readMessages!(cursor, pageSize);
    if (!page || !Array.isArray(page.messages)) return { complete: false, texts: [], lastNativeSeq: 0 };
    for (const m of page.messages) {
      texts.push(messageText(m));
      const seq = typeof m.nativeSeq === 'number' ? m.nativeSeq : undefined;
      if (seq !== undefined && seq > lastNativeSeq) lastNativeSeq = seq;
    }
    if (!page.hasMore) return { complete: true, texts, lastNativeSeq };
    if (typeof page.nextCursor !== 'string' || !page.nextCursor || page.nextCursor === cursor) {
      // hasMore=true but cursor not advancing -> incomplete/broken pagination, never treat as complete absence proof
      return { complete: false, texts, lastNativeSeq };
    }
    cursor = page.nextCursor;
  }
  return { complete: false, texts, lastNativeSeq };
}

/**
 * Crash/restart delivery reconciliation:
 * - Prefer readMessages transcript search for `record.marker` (`wb-delivery:<deliveryId>`).
 * - Marker found -> confirm delivered + advance lastDeliveredEventSeq, DO NOT resend, resume subscription.
 * - Full transcript read complete AND marker absent AND session idle -> resend SAME deliveryId AT MOST once.
 * - Read incomplete/error OR no reliable verification (ACP without readMessages/load probe) -> never blindly resend
 *   into old session; mark uncertain and return action 'recreate_native_session'.
 */
export async function reconcilePendingDeliveries(input: ReconcilePendingInput): Promise<ReconcilePendingResult> {
  const repo = input.repo ?? input.machine?.repo ?? (input.db
    ? new DeliveryRepo(input.db, {
        ...(input.artifactStore ? { artifactStore: input.artifactStore } : {}),
        ...(input.now ? { now: input.now } : {}),
      })
    : undefined);
  if (!repo) throw new Error('reconcilePendingDeliveries requires repo, machine or db');
  const machine = input.machine ?? new DeliveryMachine(repo, input.now ? { now: input.now } : {});

  const candidates = repo.listReconcileCandidates(input.bindingId);
  const perDelivery: DeliveryReconcileItem[] = [];
  let confirmedCount = 0;
  let resentCount = 0;
  let recreateCount = 0;

  const hasReadMessages = typeof input.driverHandle.readMessages === 'function';

  let readResult: { complete: boolean; texts: string[]; lastNativeSeq: number } | null = null;
  let readThrew = false;
  if (hasReadMessages && candidates.length > 0) {
    try {
      readResult = await readAllMarkerTexts(input.driverHandle, input.maxPages ?? 20, input.pageSize ?? 50);
    } catch {
      readThrew = true;
    }
  }

  const sessionIdle = candidates.length > 0 ? await resolveSessionIdle(input) : true;

  const sendOnce = async (rec: DeliveryRecord): Promise<boolean> => {
    // At most ONE send attempt per delivery per reconcile invocation; same deliveryId & marker.
    const fresh = repo.getById(rec.deliveryId)!;
    if (fresh.status === 'delivered' || fresh.status === 'superseded') return false;
    const text = (await repo.loadPayloadText(rec)) ?? '';
    if (!text) return false;
    const outcome = await machine.sendPreparedDelivery({
      deliveryId: rec.deliveryId,
      driverHandle: input.driverHandle,
      textWithMarker: text,
      ...(input.signal ? { signal: input.signal } : {}),
    });
    return outcome.sent && outcome.status !== 'uncertain';
  };

  for (const rec of candidates) {
    if (rec.status === 'delivered' || rec.status === 'superseded') continue;

    if (hasReadMessages) {
      if (readThrew || !readResult || !readResult.complete) {
        // Incomplete/failed read can NEVER prove marker absent -> do not resend blindly
        machine.markUncertain(rec.deliveryId, readThrew ? 'read_messages_failed' : 'read_messages_incomplete');
        recreateCount += 1;
        perDelivery.push({
          deliveryId: rec.deliveryId,
          logicalTurnKey: rec.logicalTurnKey,
          action: 'recreate_native_session',
          status: repo.getById(rec.deliveryId)!.status,
          resent: false,
          foundMarker: false,
        });
        continue;
      }

      const found = readResult.texts.some((t) => t.includes(rec.marker));
      if (found) {
        const updated = machine.confirmDelivery(rec.deliveryId, { eventSeq: readResult.lastNativeSeq });
        confirmedCount += 1;
        perDelivery.push({
          deliveryId: rec.deliveryId,
          logicalTurnKey: rec.logicalTurnKey,
          action: 'already_delivered',
          status: updated.status,
          resent: false,
          foundMarker: true,
        });
        continue;
      }

      if (sessionIdle) {
        const didSend = await sendOnce(rec);
        if (didSend) resentCount += 1;
        perDelivery.push({
          deliveryId: rec.deliveryId,
          logicalTurnKey: rec.logicalTurnKey,
          action: didSend ? 'resend' : 'resume_subscription',
          status: repo.getById(rec.deliveryId)!.status,
          resent: didSend,
          foundMarker: false,
        });
      } else {
        // Session busy: leave sent_awaiting_ack and resume event subscription instead of double-sending
        perDelivery.push({
          deliveryId: rec.deliveryId,
          logicalTurnKey: rec.logicalTurnKey,
          action: 'resume_subscription',
          status: repo.getById(rec.deliveryId)!.status,
          resent: false,
          foundMarker: false,
        });
      }
      continue;
    }

    // No readMessages on driver (typical ACP): try controlled load probe if supplied
    if (input.controlledLoadProbe) {
      const probe = await input.controlledLoadProbe({ bindingId: input.bindingId, marker: rec.marker });
      if (probe === null) {
        machine.markUncertain(rec.deliveryId, 'controlled_load_probe_unavailable');
        recreateCount += 1;
        perDelivery.push({
          deliveryId: rec.deliveryId,
          logicalTurnKey: rec.logicalTurnKey,
          action: 'recreate_native_session',
          status: repo.getById(rec.deliveryId)!.status,
          resent: false,
          foundMarker: false,
        });
      } else if (probe.found) {
        const updated = machine.confirmDelivery(rec.deliveryId, probe.eventSeq !== undefined ? { eventSeq: probe.eventSeq } : {});
        confirmedCount += 1;
        perDelivery.push({
          deliveryId: rec.deliveryId,
          logicalTurnKey: rec.logicalTurnKey,
          action: 'already_delivered',
          status: updated.status,
          resent: false,
          foundMarker: true,
        });
      } else if (sessionIdle) {
        const didSend = await sendOnce(rec);
        if (didSend) resentCount += 1;
        perDelivery.push({
          deliveryId: rec.deliveryId,
          logicalTurnKey: rec.logicalTurnKey,
          action: didSend ? 'resend' : 'resume_subscription',
          status: repo.getById(rec.deliveryId)!.status,
          resent: didSend,
          foundMarker: false,
        });
      } else {
        perDelivery.push({
          deliveryId: rec.deliveryId,
          logicalTurnKey: rec.logicalTurnKey,
          action: 'resume_subscription',
          status: repo.getById(rec.deliveryId)!.status,
          resent: false,
          foundMarker: false,
        });
      }
      continue;
    }

    // Cannot verify ACP delivery (no readMessages & no controlled load probe): mark uncertain & recommend fresh binding
    machine.markUncertain(rec.deliveryId, 'acp_marker_unverifiable_without_read_messages');
    recreateCount += 1;
    perDelivery.push({
      deliveryId: rec.deliveryId,
      logicalTurnKey: rec.logicalTurnKey,
      action: 'recreate_native_session',
      status: repo.getById(rec.deliveryId)!.status,
      resent: false,
      foundMarker: false,
    });
  }

  const overallAction: ReconcilePendingResult['action'] =
    recreateCount > 0 ? 'recreate_native_session' :
    resentCount > 0 ? 'resend' :
    perDelivery.length > 0 ? 'resume_subscription' : 'none';

  return {
    bindingId: input.bindingId,
    action: overallAction,
    perDelivery,
    confirmedCount,
    resentCount,
    recreateCount,
    lastDeliveredEventSeq: repo.getLastDeliveredEventSeq(input.bindingId),
    ...(overallAction === 'recreate_native_session'
      ? { message: 'Some deliveries are uncertain on this binding; retire/recreate native binding and deliver fresh Capsule to the new binding (never double-inject into uncertain old session).' }
      : overallAction === 'resume_subscription'
        ? { message: 'Resume event subscription to track remaining deliveries; no duplicate prompt injection.' }
        : {}),
  };
}

/**
 * Resumes live event subscription after reconcile so confirmations arriving via user message echo / settle
 * advance pending deliveries to delivered and bump lastDeliveredEventSeq monotonically.
 */
export function startDeliveryEventSubscription(input: {
  driverHandle: ReconcileDriverHandleLike;
  machine: DeliveryMachine;
  bindingId: string;
  deliveryIds?: readonly string[];
  afterNativeSeq?: number;
}): { stop(): void; done: Promise<string[]> } {
  const ac = new AbortController();
  const confirmed = new Set<string>();
  const watch = new Set(input.deliveryIds ?? input.machine.repo.listReconcileCandidates(input.bindingId).map((d) => d.deliveryId));

  const done = (async () => {
    if (!input.driverHandle.subscribe) return [];
    try {
      for await (const ev of input.driverHandle.subscribe(input.afterNativeSeq)) {
        if (ac.signal.aborted) break;
        const payload = (ev && typeof ev === 'object' ? ev : {}) as Record<string, unknown>;
        const type = String(payload.type ?? '');
        for (const deliveryId of watch) {
          const before = input.machine.repo.getById(deliveryId);
          if (!before || before.status === 'delivered' || before.status === 'superseded') continue;
          // Check generic event text for marker or session_settled heuristic
          const text = JSON.stringify(payload);
          const matchesMarker = text.includes(before.marker);
          const updated = matchesMarker
            ? input.machine.observeRuntimeEvent(deliveryId, { type: 'message_completed', text, nativeSeq: typeof payload.nativeSeq === 'number' ? payload.nativeSeq : undefined })
            : type === 'session_settled' && before.status === 'sent_awaiting_ack' && before.eventToSeq > 0
              ? input.machine.confirmDelivery(deliveryId, { eventSeq: before.eventToSeq })
              : before;
          if (updated && updated.status === 'delivered') confirmed.add(deliveryId);
        }
      }
    } catch {
      // stream ended on close/crash
    }
    return [...confirmed];
  })();

  return {
    stop: () => { ac.abort(); },
    done,
  };
}
