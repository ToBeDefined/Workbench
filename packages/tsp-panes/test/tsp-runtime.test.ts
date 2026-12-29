import { afterEach, describe, expect, it, vi } from 'vitest';
import { Surface, View, ViewError, ui } from '@stencil-hq/tern';
import type { OutMessage, SessionInput } from '@stencil-hq/tern';
import { jsx, jsxs } from '@stencil-hq/tern/jsx-runtime';
import { isViewErrorLike, startTspPane } from '../src/runtime.js';
import type { SessionLike, SurfaceLike, TspPaneHandle } from '../src/runtime.js';
import { buildPaneSnapshotModel, mapPaneEvent } from '../src/view-model.js';

const liveHandles: TspPaneHandle[] = [];
afterEach(async () => {
  for (const h of liveHandles.splice(0)) {
    await h.close();
  }
});

function makeInMemorySurface(id = 's1') {
  const sent: OutMessage[] = [];
  const surface = new Surface(
    {
      send(message: OutMessage) {
        sent.push(message);
      },
      credits() {
        return 1000;
      },
      dropped() {},
    },
    id,
    { id, mode: 'inline', font: 'sans', closable: true, listen: true }
  );
  return { surface, sent };
}

function sessionForSurface(surface: SurfaceLike, inputs: SessionInput[] = [], onClose?: () => void): SessionLike {
  let closed = false;
  return {
    get closed() {
      return closed;
    },
    open(options) {
      expect(options.mode).toBeDefined();
      return surface;
    },
    async *[Symbol.asyncIterator]() {
      for (const item of inputs) yield item;
      while (!closed) {
        await new Promise((r) => setTimeout(r, 5));
      }
    },
    async close() {
      closed = true;
      onClose?.();
    },
  };
}

describe('M2-TSP-01 TSP pane runtime & pure view-model mapping', () => {
  it('startTspPane returns null without throwing when connect returns null or throws (non-Tern fallback)', async () => {
    const onEvent = vi.fn();
    const h1 = await startTspPane({
      app: 'wb-mission',
      mode: 'screen',
      title: 'Mission Control',
      font: 'sans',
      closable: true,
      onEvent,
      connectImpl: async () => null,
    });
    expect(h1).toBeNull();

    const h2 = await startTspPane({
      app: 'wb-mission',
      mode: 'inline',
      title: 'Mission',
      onEvent,
      connectImpl: async () => {
        throw new Error('no TTY / TERN_TSP unavailable');
      },
    });
    expect(h2).toBeNull();
    expect(onEvent).not.toHaveBeenCalled();
  });

  it('renders TSX-built TSP trees through real Surface and diffs v1->v2, while ViewError is captured into onEvent', async () => {
    const { surface, sent } = makeInMemorySurface('sf-main');
    const mockSurface: SurfaceLike = {
      id: surface.id,
      get closed() {
        return surface.closed;
      },
      render(view: unknown) {
        surface.render(view as Parameters<Surface['render']>[0]);
      },
      async close() {
        await surface.close();
      },
    };
    const sess = sessionForSurface(mockSurface);
    const events: Array<{ type: string; isViewError?: boolean | undefined; message?: string | undefined; error?: unknown }> = [];
    const handle = (await startTspPane({
      app: 'wb-cockpit',
      mode: 'inline',
      title: 'Cockpit',
      font: 'sans',
      closable: true,
      onEvent: (ev) => events.push(ev),
      connectImpl: async () => sess,
    })) as TspPaneHandle;
    expect(handle).not.toBeNull();

    const v1 = jsxs('card', {
      head: 'Deploy',
      children: [
        jsx('text', { children: 'Version 1' }, 'status-text'),
        jsx('button', { variant: 'primary', onClick: () => {} }, 'deploy-btn', 'deploy-btn'),
      ],
    });
    handle.render(v1);
    expect(sent.length).toBeGreaterThan(0);

    const snap1 = buildPaneSnapshotModel(v1);
    expect(snap1.main).not.toBeNull();
    liveHandles.push(handle);
    expect(snap1.main!.c?.[0]?.k).toBe('card');
    expect(snap1.nodeIds.length).toBe(snap1.nodeCount);
    expect(new Set(snap1.nodeIds).size).toBe(snap1.nodeIds.length);
    expect(snap1.nodeIds.every((id) => typeof id === 'string' && id.length > 0)).toBe(true);
    expect(JSON.parse(JSON.stringify(snap1))).toEqual(snap1);

    const v2 = jsxs('card', {
      head: 'Deploy',
      children: [jsx('text', { children: 'Version 2 healthy' }, 'status-text')],
    });
    handle.render(v2);
    const snap2 = buildPaneSnapshotModel(v2);
    expect(snap2.nodeCount).toBeLessThan(snap1.nodeCount);
    const view1 = View.from(v1);
    const view2 = View.from(v2);
    const ops = view1.ops(view2, surface.id);
    expect(Array.isArray(ops)).toBe(true);
    expect(ops.length).toBeGreaterThan(0);

    const dupTree = jsxs('col', {
      children: [
        jsx('text', { children: 'a' }, 'dup-key'),
        jsx('text', { children: 'b' }, 'dup-key'),
      ],
    });
    expect(() => handle.render(dupTree)).not.toThrow();

    expect(events.length).toBe(1);
    const errEv = events[0]!;
    expect(errEv.type).toBe('error');
    expect(errEv.isViewError).toBe(true);
    expect(errEv.message).toMatch(/duplicate child key/i);
    expect(errEv.error).toBeInstanceOf(ViewError);
    expect(isViewErrorLike(errEv.error)).toBe(true);

    handle.render(v1);
    expect(events).toHaveLength(1);

    const sessionClosed = vi.fn();
    const s2 = sessionForSurface(mockSurface, [], sessionClosed);
    const h2 = (await startTspPane({
      app: 't',
      mode: 'flow',
      title: 'T',
      onEvent: () => {},
      connectImpl: async () => s2,
    }))!;
    await h2.close();
    await h2.closed;
    expect(h2.isClosed).toBe(true);
    expect(sessionClosed).toHaveBeenCalledTimes(1);
    await handle.close();
  });

  it('maps action click, table select, input change and key events and routes to pushed handlers', async () => {
    const { surface } = makeInMemorySurface('s2');
    const inputs: SessionInput[] = [
      { type: 'event', event: { ev: 'action', sf: 's2', id: 'btn-approve', act: 'click', item: 'task-7', raw: {} } },
      { type: 'event', event: { ev: 'select', sf: 's2', id: 'tbl-jobs', item: 'row-42', raw: {} } },
      { type: 'event', event: { ev: 'change', sf: 's2', id: 'inp-filter', value: 'abc', raw: {} } },
      { type: 'key', key: { name: 'escape', ctrl: false, alt: false, shift: false, meta: false } },
    ];
    const sess = sessionForSurface(surface, inputs);
    const events: Array<Record<string, unknown>> = [];
    const pushed: Array<Record<string, unknown>> = [];
    let exitCode: number | undefined;

    const handle = (await startTspPane({
      app: 'wb-events',
      mode: 'screen',
      title: 'Events',
      onEvent: (ev) => events.push(ev as unknown as Record<string, unknown>),
      onExit: (code) => {
        exitCode = code;
      },
      connectImpl: async () => sess,
    }))!;

    const remove = handle.pushInputHandler((ev) => {
      pushed.push(ev as unknown as Record<string, unknown>);
    });

    const deadline = Date.now() + 2000;
    while (events.length < 4 && Date.now() < deadline) {
      await new Promise((r) => setTimeout(r, 5));
    }

    expect(events).toHaveLength(4);
    expect(pushed).toHaveLength(4);

    expect(events[0]).toMatchObject({ type: 'action', act: 'click', actionId: 'click', itemId: 'task-7', nodeId: 'btn-approve' });
    expect(events[1]).toMatchObject({ type: 'select', itemId: 'row-42', nodeId: 'tbl-jobs' });
    expect(events[2]).toMatchObject({ type: 'change', value: 'abc', itemId: 'inp-filter' });
    expect(events[3]).toMatchObject({ type: 'key', key: 'escape' });

    remove();
    const extra = mapPaneEvent({ type: 'event', event: { ev: 'action', sf: 's2', id: 'x', act: 'ping', raw: {} } });
    handle.pushInputHandler((ev) => {
      if (ev.act === 'ping') pushed.push({ ping: true });
    });
    expect(extra.type).toBe('action');

    await handle.close();
    await handle.closed;
    expect(exitCode).toBe(0);
  });

  it('pure view-model helpers handle ui builders, direct TspEvent and unknown input deterministically', () => {
    const node = ui.card({ head: 'H' }, ui.md({ text: '**hi**' }));
    const model = buildPaneSnapshotModel(node);
    expect(model.main?.k).toBe('col');
    expect(model.main?.c?.[0]?.k).toBe('card');
    expect(model.main?.id).toBeTruthy();
    expect(model.nodeCount).toBeGreaterThanOrEqual(2);
    expect(buildPaneSnapshotModel(null)).toEqual({ main: null, regions: {}, nodeIds: [], nodeCount: 0 });

    const direct = mapPaneEvent({ ev: 'action', sf: 's1', id: 'b1', act: 'click' });
    expect(direct.actionId).toBe('click');
    expect(direct.itemId).toBe('b1');

    const simpleChange = mapPaneEvent({ type: 'change', id: 'f1', text: 'typed' });
    expect(simpleChange.type).toBe('change');
    expect(simpleChange.value).toBe('typed');

    const unknown = mapPaneEvent(42);
    expect(unknown).toEqual({ type: 'unknown', raw: 42 });
  });
});
