import net from 'node:net';

/**
 * Transparent TCP relay for chaos injection on raw byte streams.
 * Only byte-stream safe chaos primitives are used (drop / blackhole stall / latency / throttle).
 * Never duplicates or reorders raw bytes on TLS sockets.
 */
export async function createChaosTcpProxy({ targetHost = '127.0.0.1', targetPort, listenHost = '127.0.0.1', listenPort = 0 }) {
  const pairs = new Set();
  let latencyMs = 0;
  let jitterMs = 0;
  let throttleBps = 0;
  let totalConnections = 0;
  let closed = false;

  const server = net.createServer((clientSock) => {
    if (closed) { clientSock.destroy(); return; }
    totalConnections += 1;
    const upSock = net.createConnection({ host: targetHost, port: targetPort });

    const pair = {
      clientSock,
      upSock,
      closed: false,
      blackholeUntil: 0,
      blackholeManual: false,
      toUp: [],
      toClient: [],
      toUpBytes: 0,
      toClientBytes: 0,
      pendingTimers: new Set(),
    };
    pairs.add(pair);

    const cleanup = () => {
      if (pair.closed) return;
      pair.closed = true;
      pairs.delete(pair);
      for (const t of pair.pendingTimers) clearTimeout(t);
      pair.pendingTimers.clear();
      try { clientSock.destroy(); } catch { /* ignore */ }
      try { upSock.destroy(); } catch { /* ignore */ }
    };

    const pump = (dir) => {
      const q = dir === 'up' ? pair.toUp : pair.toClient;
      const dest = dir === 'up' ? pair.upSock : pair.clientSock;
      if (pair.closed || dest.destroyed || !dest.writable) return;
      if (pair.blackholeManual || Date.now() < pair.blackholeUntil) return;

      while (q.length > 0) {
        if (pair.blackholeManual || Date.now() < pair.blackholeUntil) return;
        const buf = q[0];
        let slice = buf;
        if (throttleBps > 0 && slice.byteLength > Math.max(64, Math.floor(throttleBps / 20))) {
          slice = buf.subarray(0, Math.max(64, Math.floor(throttleBps / 20)));
        }
        const ok = dest.write(slice);
        if (slice.byteLength === buf.byteLength) q.shift();
        else q[0] = buf.subarray(slice.byteLength);

        if (!ok) {
          const src = dir === 'up' ? clientSock : upSock;
          src.pause();
          dest.once('drain', () => {
            src.resume();
            pump(dir);
          });
          return;
        }
        if (throttleBps > 0) {
          const timer = setTimeout(() => {
            pair.pendingTimers.delete(timer);
            pump(dir);
          }, 50);
          pair.pendingTimers.add(timer);
          return;
        }
      }
    };

    const enqueue = (dir, chunk) => {
      if (pair.closed) return;
      const q = dir === 'up' ? pair.toUp : pair.toClient;
      if (latencyMs > 0 || jitterMs > 0) {
        const delay = Math.max(0, latencyMs + (Math.random() * 2 - 1) * jitterMs);
        const timer = setTimeout(() => {
          pair.pendingTimers.delete(timer);
          if (pair.closed) return;
          q.push(Buffer.from(chunk));
          pump(dir);
        }, delay);
        pair.pendingTimers.add(timer);
      } else {
        q.push(Buffer.from(chunk));
        pump(dir);
      }
    };

    // Resume pumps after blackhole expiry.
    const tick = setInterval(() => {
      pump('up');
      pump('down');
    }, 25);
    pair.pendingTimers.add(tick);

    clientSock.on('data', (c) => enqueue('up', c));
    upSock.on('data', (c) => enqueue('down', c));
    clientSock.on('error', cleanup);
    upSock.on('error', cleanup);
    clientSock.on('close', cleanup);
    upSock.on('close', cleanup);
    upSock.on('connect', () => {
      pump('up');
      pump('down');
    });
  });

  await new Promise((resolve, reject) => {
    server.once('error', reject);
    server.listen(listenPort, listenHost, () => { server.off('error', reject); resolve(); });
  });

  const port = server.address().port;

  return {
    port,
    host: listenHost,
    wsUrl(pathname = '/runner') {
      return `ws://${listenHost}:${port}${pathname}`;
    },
    dropConnections() {
      const snapshot = Array.from(pairs);
      for (const pair of snapshot) {
        try { pair.clientSock.destroy(); } catch { /* ignore */ }
        try { pair.upSock.destroy(); } catch { /* ignore */ }
      }
    },
    blackhole(ms) {
      const until = Date.now() + ms;
      for (const pair of pairs) pair.blackholeUntil = Math.max(pair.blackholeUntil, until);
    },
    setBlackhole(on) {
      for (const pair of pairs) {
        pair.blackholeManual = Boolean(on);
        if (!on) pair.blackholeUntil = 0;
      }
    },
    addLatency(ms, jitter = 0) {
      latencyMs = Math.max(0, Number(ms) || 0);
      jitterMs = Math.max(0, Number(jitter) || 0);
    },
    throttleBps(bps) {
      throttleBps = Math.max(0, Number(bps) || 0);
    },
    get activeConnections() { return pairs.size; },
    get stats() { return { totalConnections, activeConnections: pairs.size, latencyMs, throttleBps }; },
    async close() {
      closed = true;
      const snapshot = Array.from(pairs);
      for (const pair of snapshot) {
        for (const t of pair.pendingTimers) clearTimeout(t);
        pair.pendingTimers.clear();
        try { pair.clientSock.destroy(); } catch { /* ignore */ }
        try { pair.upSock.destroy(); } catch { /* ignore */ }
      }
      pairs.clear();
      await new Promise((r) => server.close(() => r()));
    },
  };
}
