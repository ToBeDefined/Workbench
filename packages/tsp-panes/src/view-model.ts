import { REGIONS, View } from '@stencil-hq/tern';
import type { Renderable, WireNode } from '@stencil-hq/tern';

export interface PaneEvent {
  type: string;
  kind?: string | undefined;
  surfaceId?: string | undefined;
  nodeId?: string | undefined;
  itemId?: string | undefined;
  item?: unknown;
  actionId?: string | undefined;
  action?: string | undefined;
  act?: string | undefined;
  value?: unknown;
  values?: unknown;
  text?: string | undefined;
  checked?: boolean | undefined;
  name?: string | undefined;
  open?: boolean | undefined;
  collapsed?: boolean | undefined;
  key?: string | undefined;
  keyName?: string | undefined;
  ctrl?: boolean | undefined;
  alt?: boolean | undefined;
  shift?: boolean | undefined;
  meta?: boolean | undefined;
  message?: string | undefined;
  reasonCode?: string | undefined;
  error?: unknown;
  errorName?: string | undefined;
  isViewError?: boolean | undefined;
  bytes?: Uint8Array | undefined;
  raw?: unknown;
}

export interface PaneSnapshotModel {
  main: WireNode | null;
  regions: Partial<Record<'main' | 'dock' | 'layer', WireNode>>;
  nodeIds: string[];
  nodeCount: number;
}

function isRecord(v: unknown): v is Record<string, unknown> {
  return v !== null && typeof v === 'object' && !Array.isArray(v);
}

function nonEmptyString(v: unknown): string | undefined {
  return typeof v === 'string' && v.length > 0 ? v : undefined;
}

function mapTspEventRecord(ev: Record<string, unknown>): PaneEvent {
  const evType = String(ev.ev ?? ev.type ?? 'unknown');
  const surfaceId = nonEmptyString(ev.sf);
  const nodeId = nonEmptyString(ev.id);
  const itemRaw = nonEmptyString(ev.item);
  const itemId = itemRaw ?? nodeId;
  const raw = ev.raw !== undefined && isRecord(ev.raw) ? ev : ev;

  const base: PaneEvent = {
    type: evType,
    raw,
  };
  if (surfaceId !== undefined) base.surfaceId = surfaceId;
  if (nodeId !== undefined) base.nodeId = nodeId;
  if (itemId !== undefined) base.itemId = itemId;
  if (ev.item !== undefined) base.item = ev.item;

  switch (evType) {
    case 'action': {
      const act = nonEmptyString(ev.act) ?? nonEmptyString(ev.action) ?? '';
      base.actionId = act;
      base.action = act;
      base.act = act;
      if (ev.value !== undefined) base.value = ev.value;
      if (ev.checked !== undefined) base.checked = Boolean(ev.checked);
      if (ev.values !== undefined) base.values = ev.values;
      return base;
    }
    case 'select':
    case 'activate': {
      if (ev.values !== undefined) base.values = ev.values;
      if (ev.value !== undefined) base.value = ev.value;
      return base;
    }
    case 'change': {
      if (ev.value !== undefined) base.value = ev.value;
      else if (ev.text !== undefined) base.value = ev.text;
      else if (ev.checked !== undefined) base.value = ev.checked;
      else if (ev.on !== undefined) base.value = ev.on;
      if (ev.text !== undefined) base.text = String(ev.text);
      if (ev.checked !== undefined) base.checked = Boolean(ev.checked);
      if (typeof ev.name === 'string') base.name = ev.name;
      if (ev.values !== undefined) base.values = ev.values;
      return base;
    }
    case 'input':
    case 'range': {
      if (ev.value !== undefined) base.value = ev.value;
      return base;
    }
    case 'toggle': {
      if (ev.open !== undefined) base.open = Boolean(ev.open);
      if (ev.collapsed !== undefined) base.collapsed = Boolean(ev.collapsed);
      return base;
    }
    case 'error': {
      const msg = typeof ev.msg === 'string' ? ev.msg : typeof ev.message === 'string' ? ev.message : 'TSP error event';
      base.message = msg;
      base.reasonCode = 'TSP_ERROR';
      base.error = ev.error ?? msg;
      base.isViewError = false;
      return base;
    }
    case 'gone': {
      base.reasonCode = 'SURFACE_GONE';
      return base;
    }
    default:
      if (ev.value !== undefined) base.value = ev.value;
      return base;
  }
}

export function mapPaneEvent(input: unknown): PaneEvent {
  if (!isRecord(input)) {
    return { type: 'unknown', raw: input };
  }
  if (input.type === 'key' && isRecord(input.key)) {
    const k = input.key;
    const name = String(k.name ?? '');
    const ev: PaneEvent = {
      type: 'key',
      key: name,
      keyName: name,
      raw: input,
    };
    if (typeof k.text === 'string') ev.text = k.text;
    if (typeof k.ctrl === 'boolean') ev.ctrl = k.ctrl;
    if (typeof k.alt === 'boolean') ev.alt = k.alt;
    if (typeof k.shift === 'boolean') ev.shift = k.shift;
    if (typeof k.meta === 'boolean') ev.meta = k.meta;
    return ev;
  }
  if (input.type === 'clipboard') {
    return {
      type: 'clipboard',
      ...(input.bytes instanceof Uint8Array ? { bytes: input.bytes } : {}),
      raw: input,
    };
  }
  if (input.type === 'event' && isRecord(input.event)) {
    const mapped = mapTspEventRecord(input.event);
    mapped.raw = input;
    return mapped;
  }
  if (typeof input.ev === 'string' || typeof input.type === 'string') {
    return mapTspEventRecord(input);
  }
  return { type: 'unknown', raw: input };
}

export function buildRenderErrorEvent(err: unknown, isViewError: boolean): PaneEvent {
  const message = err instanceof Error ? err.message : typeof err === 'string' ? err : 'Unknown TSP render error';
  const errorName = err instanceof Error ? err.name : isViewError ? 'ViewError' : 'Error';
  return {
    type: 'error',
    kind: 'error',
    reasonCode: isViewError ? 'VIEW_ERROR' : 'RENDER_ERROR',
    message,
    error: err,
    errorName,
    isViewError,
  };
}

function walkWireIds(node: WireNode, ids: string[]): void {
  ids.push(node.id);
  for (const child of node.c ?? []) walkWireIds(child, ids);
}

export function buildPaneSnapshotModel(view: unknown): PaneSnapshotModel {
  if (view === null || view === undefined) {
    return { main: null, regions: {}, nodeIds: [], nodeCount: 0 };
  }
  const v = View.from(view as Renderable);
  const regions: PaneSnapshotModel['regions'] = {};
  const nodeIds: string[] = [];
  REGIONS.forEach((name, idx) => {
    const tree = v.regions[idx];
    if (tree) {
      const wire = tree.wire();
      regions[name] = wire;
      walkWireIds(wire, nodeIds);
    }
  });
  const main = regions.main ?? null;
  return {
    main,
    regions,
    nodeIds,
    nodeCount: nodeIds.length,
  };
}

export function nodeToWireJson(view: unknown): unknown {
  if (view && typeof (view as { toJSON?: unknown }).toJSON === 'function') {
    return (view as { toJSON(): unknown }).toJSON();
  }
  return view ?? null;
}
