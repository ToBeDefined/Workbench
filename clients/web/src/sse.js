import { WEB_API_PATHS } from './api.js';

export const DEFAULT_SSE_EVENT_TYPES = Object.freeze([
  'gate_resolved',
  'gate.created',
  'gate.updated',
  'task_created',
  'task_updated',
  'task_completed',
  'evidence_added',
  'domain_event',
]);

export function parseSsePayload(rawData) {
  if (typeof rawData !== 'string') return rawData;
  try {
    return JSON.parse(rawData);
  } catch {
    return { text: rawData };
  }
}

export function createSseClient({ url = WEB_API_PATHS.events, EventSourceImpl, onEvent, onStatus, eventTypes = DEFAULT_SSE_EVENT_TYPES } = {}) {
  let es = null;
  let closedByUser = false;

  function handleMessage(ev) {
    if (typeof onEvent !== 'function') return;
    const lastEventId = ev && typeof ev.lastEventId === 'string' && ev.lastEventId !== '' ? ev.lastEventId : undefined;
    onEvent({
      eventId: lastEventId,
      lastEventId,
      eventType: ev && typeof ev.type === 'string' ? ev.type : 'message',
      data: parseSsePayload(ev ? ev.data : undefined),
      receivedAt: Date.now(),
    });
  }

  function start() {
    if (es) return es;
    closedByUser = false;
    const ES = EventSourceImpl ?? globalThis.EventSource;
    if (typeof ES !== 'function') {
      if (typeof onStatus === 'function') onStatus({ status: 'error', error: 'EventSource is not available in this environment' });
      return null;
    }
    es = new ES(url, { withCredentials: true });
    es.onopen = () => {
      if (!closedByUser && typeof onStatus === 'function') onStatus({ status: 'connected' });
    };
    es.onerror = () => {
      if (!closedByUser && typeof onStatus === 'function') onStatus({ status: 'reconnecting' });
    };
    if (typeof es.addEventListener === 'function') {
      es.addEventListener('message', handleMessage);
      for (const type of eventTypes) {
        if (type !== 'message') es.addEventListener(type, handleMessage);
      }
    } else {
      es.onmessage = handleMessage;
    }
    return es;
  }

  function close() {
    closedByUser = true;
    if (es) {
      if (typeof es.close === 'function') es.close();
      es = null;
    }
    if (typeof onStatus === 'function') onStatus({ status: 'disconnected' });
  }

  return {
    start,
    close,
    get source() { return es; },
    get readyState() { return es ? es.readyState : 2; },
  };
}
