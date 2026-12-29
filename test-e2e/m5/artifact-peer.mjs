import net from 'node:net';
import fs from 'node:fs';
import { ArtifactReceiver, FileArtifactTransferPort, sha256Hex } from '../../packages/protocol/dist/artifact-stream.js';
import { ArtifactChunkStore } from '../../packages/protocol/dist/chunk-store.js';
export { sha256Hex };

// Frame: [1B kind: 0=control JSON | 1=binary][4B jsonHeaderLen BE][jsonBytes][rawPayloadBytes]
// Pure binary framing — payload bytes are NEVER base64-encoded.
export function encodeArtifactFrame(header, payload) {
  if (!payload) {
    const json = Buffer.from(JSON.stringify(header), 'utf8');
    const head = Buffer.alloc(5);
    head[0] = 0;
    head.writeUInt32BE(json.byteLength, 1);
    return Buffer.concat([head, json]);
  }
  const hdrJson = Buffer.from(JSON.stringify({ header }), 'utf8');
  const head = Buffer.alloc(5);
  head[0] = 1;
  head.writeUInt32BE(hdrJson.byteLength, 1);
  return Buffer.concat([head, hdrJson, Buffer.from(payload)]);
}

export function createFrameDecoder(onFrame) {
  let buf = Buffer.alloc(0);
  return (chunk) => {
    const b = Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk);
    buf = buf.byteLength === 0 ? b : Buffer.concat([buf, b]);
    for (let guard = 0; guard < 10000; guard += 1) {
      if (buf.byteLength < 5) return;
      const type = buf[0];
      const jsonLen = buf.readUInt32BE(1);
      if (type === 0) {
        if (buf.byteLength < 5 + jsonLen) return;
        const msg = JSON.parse(buf.subarray(5, 5 + jsonLen).toString('utf8'));
        buf = buf.subarray(5 + jsonLen);
        onFrame({ kind: 'control', msg });
      } else {
        if (buf.byteLength < 5 + jsonLen) return;
        const hdrWrap = JSON.parse(buf.subarray(5, 5 + jsonLen).toString('utf8'));
        const len = Number(hdrWrap.header.length);
        if (buf.byteLength < 5 + jsonLen + len) return;
        const payload = Buffer.from(buf.subarray(5 + jsonLen, 5 + jsonLen + len));
        buf = buf.subarray(5 + jsonLen + len);
        onFrame({ kind: 'binary', header: hdrWrap.header, payload });
      }
    }
  };
}

export function socketToArtifactDuplex(sock) {
  const ctrlCbs = new Set();
  const binCbs = new Set();
  sock.on('data', createFrameDecoder((frame) => {
    if (frame.kind === 'control') for (const cb of ctrlCbs) cb(frame.msg);
    else for (const cb of binCbs) cb(frame.header, frame.payload);
  }));
  return {
    sendControl(msg) {
      if (sock.destroyed || !sock.writable) return false;
      sock.write(encodeArtifactFrame(msg));
      return true;
    },
    sendBinary(header, payload) {
      if (sock.destroyed || !sock.writable) return false;
      sock.write(encodeArtifactFrame(header, payload));
      return true;
    },
    onControl(cb) { ctrlCbs.add(cb); return () => ctrlCbs.delete(cb); },
    onBinary(cb) { binCbs.add(cb); return () => binCbs.delete(cb); },
  };
}

export async function connectTcpArtifactDuplex(port, host = '127.0.0.1') {
  const sock = net.createConnection({ host, port });
  await new Promise((resolve, reject) => {
    sock.once('connect', resolve);
    sock.once('error', reject);
  });
  return { duplex: socketToArtifactDuplex(sock), socket: sock, close() { sock.destroy(); } };
}

// Server subprocess entry: shared ArtifactReceiver (shared chunkStore & port across reconnections).
if (process.argv[2] === '--mode' && process.argv[3] === 'server') {
  const portFile = process.argv[process.argv.indexOf('--port-file') + 1];
  const casDir = process.argv[process.argv.indexOf('--cas-dir') + 1];
  fs.mkdirSync(casDir, { recursive: true });
  const port = new FileArtifactTransferPort({ casDir });
  const chunkStore = new ArtifactChunkStore();
  const receiver = new ArtifactReceiver({ port, chunkStore });

  const server = net.createServer((sock) => {
    const duplex = socketToArtifactDuplex(sock);
    receiver.attach(duplex);
  });
  server.listen(0, '127.0.0.1', () => {
    const p = server.address().port;
    fs.writeFileSync(portFile, String(p), 'utf8');
  });
  process.on('SIGTERM', () => { server.close(() => process.exit(0)); setTimeout(() => process.exit(0), 500).unref(); });
  process.on('SIGINT', () => { server.close(() => process.exit(0)); });
}
