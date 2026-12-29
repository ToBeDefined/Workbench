import net from 'node:net';
import dns from 'node:dns';
import http from 'node:http';
import https from 'node:https';
import type { LookupOptions } from 'node:dns';

export class SsrfError extends Error {
  readonly code: string;

  constructor(code: string, message: string) {
    super(message);
    this.name = 'SsrfError';
    this.code = code;
  }
}

export interface ResolvedAddress {
  address: string;
  family: number;
}

export type DnsLookupFn = (host: string, options: { all: true; verbatim: true }) => Promise<ResolvedAddress[]>;

/**
 * Default outbound block list. Deliberately omits `::ffff:0:0/96` as a whole subnet because
 * Node 24 BlockList already unmaps `::ffff:` IPv4-mapped addresses for checking against IPv4 rules
 * (so `::ffff:127.0.0.1` matches 127/8 while `::ffff:8.8.8.8` is not falsely blocked).
 */
export function createDefaultBlockList(): net.BlockList {
  const block = new net.BlockList();
  const v4: Array<[string, number]> = [
    ['0.0.0.0', 8],
    ['10.0.0.0', 8],
    ['100.64.0.0', 10],
    ['127.0.0.0', 8],
    ['169.254.0.0', 16],
    ['172.16.0.0', 12],
    ['192.0.0.0', 24],
    ['192.168.0.0', 16],
    ['198.18.0.0', 15],
    ['224.0.0.0', 4],
    ['240.0.0.0', 4],
  ];
  for (const [addr, prefix] of v4) block.addSubnet(addr, prefix, 'ipv4');

  const v6: Array<[string, number]> = [
    ['::', 128],
    ['::1', 128],
    ['fc00::', 7],
    ['fe80::', 10],
    ['ff00::', 8],
    ['::', 96], // IPv4-compatible addresses like ::7f00:1 (NOT ::ffff:0:0/96 which would overblock mapped public IPs)
  ];
  for (const [addr, prefix] of v6) block.addSubnet(addr, prefix, 'ipv6');
  return block;
}

function checkBlockList(ip: string, blockList: net.BlockList): boolean {
  const fam = net.isIP(ip);
  if (fam === 4) return blockList.check(ip, 'ipv4');
  if (fam === 6) {
    if (blockList.check(ip, 'ipv6')) return true;
    // Manual defense for IPv4-compatible `::a.b.c.d` hex forms (e.g. ::7f00:1) if a platform BlockList differs.
    const m = ip.toLowerCase().match(/^::([0-9a-f]{1,4}):([0-9a-f]{1,4})$/);
    if (m && ip.includes(':')) {
      const hi = parseInt(m[1], 16);
      const lo = parseInt(m[2], 16);
      const v4 = `${(hi >>> 8) & 0xff}.${hi & 0xff}.${(lo >>> 8) & 0xff}.${lo & 0xff}`;
      if (hi !== 0xffff && blockList.check(v4, 'ipv4')) return true;
    }
    return false;
  }
  return true;
}

function isLoopbackIp(ip: string): boolean {
  const fam = net.isIP(ip);
  if (fam === 4) return ip.startsWith('127.');
  if (fam === 6) {
    const low = ip.toLowerCase();
    if (low === '::1' || low === '0:0:0:0:0:0:0:1') return true;
    const mapped = low.match(/::ffff:(\d+\.\d+\.\d+\.\d+)$/);
    if (mapped) return mapped[1].startsWith('127.');
  }
  return false;
}

function matchesAllowlistHost(host: string, allowlistHosts: readonly string[] | undefined): boolean {
  if (!allowlistHosts || allowlistHosts.length === 0) return false;
  const h = host.toLowerCase().replace(/\.$/, '');
  for (const rawRule of allowlistHosts) {
    const rule = rawRule.toLowerCase().trim().replace(/\.$/, '');
    if (!rule) continue;
    if (rule.startsWith('.')) {
      const apex = rule.slice(1);
      if (h === apex || h.endsWith(rule)) return true; // dot-boundary suffix match only
    } else {
      if (h === rule) return true; // exact lowercase equality only (never bare endsWith)
    }
  }
  return false;
}

export interface AssertSafeOutboundUrlOptions {
  allowHttpLoopback?: boolean | undefined;
  allowlistHosts?: string[] | undefined;
  dnsLookup?: DnsLookupFn | undefined;
  blockList?: net.BlockList | undefined;
}

export async function assertSafeOutboundUrl(
  rawUrl: string,
  opts: AssertSafeOutboundUrlOptions = {},
): Promise<{ url: URL; pinnedAddresses: ResolvedAddress[] }> {
  if (typeof rawUrl !== 'string' || !rawUrl.trim()) throw new SsrfError('INVALID_URL', 'URL must be a non-empty string');

  // Trust ONLY WHATWG URL parser canonicalization (handles 0x7f000001, octal and integer IPv4 forms).
  let url: URL;
  try {
    url = new URL(rawUrl);
  } catch {
    throw new SsrfError('INVALID_URL', `unparseable URL`);
  }

  const blockList = opts.blockList ?? createDefaultBlockList();
  const protocol = url.protocol.toLowerCase();
  if (protocol !== 'https:' && protocol !== 'http:') {
    throw new SsrfError('BLOCKED_PROTOCOL', `protocol ${protocol} is not allowed for outbound HTTP`);
  }
  if (url.username || url.password) {
    throw new SsrfError('USERINFO_FORBIDDEN', 'credentials in URL authority are forbidden');
  }

  const rawHost = url.hostname;
  const host = rawHost.replace(/^\[/, '').replace(/\]$/, '');
  if (!host) throw new SsrfError('INVALID_URL', 'missing hostname');

  const directFamily = net.isIP(host);
  if (directFamily !== 0) {
    if (protocol === 'http:') {
      if (opts.allowHttpLoopback === true && isLoopbackIp(host)) {
        return { url, pinnedAddresses: [{ address: host, family: directFamily }] };
      }
    }
    if (checkBlockList(host, blockList)) {
      throw new SsrfError('BLOCKED_IP', `IP ${host} is in blocked private/link-local/loopback range`);
    }
    if (protocol === 'http:') {
      throw new SsrfError('HTTP_NOT_LOOPBACK', 'plain http: allowed only for loopback targets when allowHttpLoopback is enabled');
    }
    return { url, pinnedAddresses: [{ address: host, family: directFamily }] };
  }

  // Domain name: resolve via injected DNS or system dns.promises.lookup.
  const lookup: DnsLookupFn = opts.dnsLookup
    ?? ((h: string, o: { all: true; verbatim: true }) => dns.promises.lookup(h, o) as Promise<ResolvedAddress[]>);

  const whitelisted = matchesAllowlistHost(host, opts.allowlistHosts);
  let resolved: ResolvedAddress[];
  try {
    resolved = await lookup(host, { all: true, verbatim: true });
  } catch {
    throw new SsrfError('DNS_LOOKUP_FAILED', `DNS lookup failed for host ${host}`);
  }
  if (!Array.isArray(resolved) || resolved.length === 0) {
    throw new SsrfError('DNS_EMPTY', `DNS lookup returned zero addresses for ${host}`);
  }

  for (const item of resolved) {
    if (!item || typeof item.address !== 'string') throw new SsrfError('DNS_INVALID_RESULT', 'invalid DNS address entry');
    const fam = item.family || net.isIP(item.address);
    if (protocol === 'http:') {
      if (opts.allowHttpLoopback !== true || !isLoopbackIp(item.address)) {
        throw new SsrfError('HTTP_NOT_LOOPBACK', 'http: target resolved to non-loopback IP');
      }
    }
    if (!whitelisted && checkBlockList(item.address, blockList)) {
      // ANY blocked answer among A/AAAA records rejects (prevents multi-record cherry-pick bypass).
      throw new SsrfError('BLOCKED_DNS_IP', `DNS answer ${item.address} for ${host} is in blocked range`);
    }
    void fam;
  }

  // Pinned addresses passed to connect-time lookup to eliminate DNS TOCTOU rebinding.
  return {
    url,
    pinnedAddresses: resolved.map((r) => ({ address: r.address, family: r.family || net.isIP(r.address) })),
  };
}

/**
 * Node http/https `lookup` callback returning ONLY pre-verified pinned addresses (never queries DNS again).
 */
export function createPinnedLookup(pinned: { address: string; family: number }[]) {
  return (hostname: string, options: LookupOptions | number | undefined, callback?: (...args: unknown[]) => void): void => {
    const cb = typeof callback === 'function' ? callback : (typeof options === 'function' ? (options as unknown as (...a: unknown[]) => void) : undefined);
    void hostname;
    if (!cb) return;
    if (!pinned || pinned.length === 0) {
      const err = new Error('no pinned addresses available') as NodeJS.ErrnoException;
      err.code = 'ENOTFOUND';
      queueMicrotask(() => cb(err));
      return;
    }
    const allFlag = typeof options === 'object' && options !== null && options.all === true;
    if (allFlag) {
      queueMicrotask(() => cb(null, pinned.map((p) => ({ address: p.address, family: p.family }))));
    } else {
      queueMicrotask(() => cb(null, pinned[0].address, pinned[0].family));
    }
  };
}

export interface SafeOutboundFetchInit {
  method?: string | undefined;
  headers?: Record<string, string> | undefined;
  body?: string | Uint8Array | undefined;
  maxBytes?: number | undefined;
  timeoutMs?: number | undefined;
  maxRedirects?: number | undefined;
  allowHttpLoopback?: boolean | undefined;
  allowlistHosts?: string[] | undefined;
  dnsLookup?: DnsLookupFn | undefined;
  blockList?: net.BlockList | undefined;
}

export interface SafeOutboundFetchResult {
  status: number;
  headers: Record<string, string | string[] | undefined>;
  bodyBytes: Uint8Array;
}

const REDIRECT_STATUSES = new Set([301, 302, 303, 307, 308]);

export async function safeOutboundFetch(rawUrl: string, init: SafeOutboundFetchInit = {}): Promise<SafeOutboundFetchResult> {
  const maxBytes = init.maxBytes ?? 5 * 1024 * 1024;
  const timeoutMs = init.timeoutMs ?? 15_000;
  const maxRedirects = Math.min(3, Math.max(0, init.maxRedirects ?? 3));
  const deadline = Date.now() + timeoutMs;

  let currentUrl = rawUrl;
  let method = String(init.method ?? 'GET').toUpperCase();
  let body: string | Uint8Array | undefined = init.body;

  for (let hop = 0; hop <= maxRedirects + 1; hop += 1) {
    const checked = await assertSafeOutboundUrl(currentUrl, {
      ...(init.allowHttpLoopback !== undefined ? { allowHttpLoopback: init.allowHttpLoopback } : {}),
      ...(init.allowlistHosts !== undefined ? { allowlistHosts: init.allowlistHosts } : {}),
      ...(init.dnsLookup !== undefined ? { dnsLookup: init.dnsLookup } : {}),
      ...(init.blockList !== undefined ? { blockList: init.blockList } : {}),
    });

    const remainingMs = Math.max(1, deadline - Date.now());
    if (Date.now() >= deadline) throw new SsrfError('OUTBOUND_TIMEOUT', 'total outbound timeout exceeded');

    const { url, pinnedAddresses } = checked;
    const isHttps = url.protocol === 'https:';
    const transport = isHttps ? https : http;

    const headers: Record<string, string> = { ...init.headers };
    // Enforce authority Host from verified URL (never spoofed Host header).
    for (const k of Object.keys(headers)) if (k.toLowerCase() === 'host') delete headers[k];
    headers.Host = url.host;
    if (body !== undefined) headers['Content-Length'] = String(Buffer.byteLength(body));

    const response = await new Promise<{ status: number; headers: http.IncomingHttpHeaders; body?: Buffer }>((resolve, reject) => {
      let settled = false;
      const finish = (fn: () => void) => { if (settled) return; settled = true; fn(); };

      const req = transport.request({
        protocol: url.protocol,
        hostname: url.hostname.replace(/^\[|\]$/g, ''),
        port: url.port || (isHttps ? 443 : 80),
        path: `${url.pathname || '/'}${url.search || ''}`,
        method,
        headers,
        lookup: createPinnedLookup(pinnedAddresses) as never,
        ...(isHttps ? { servername: net.isIP(url.hostname) === 0 ? url.hostname : undefined } : {}),
      } as https.RequestOptions, (res) => {
        const status = res.statusCode ?? 0;
        if (REDIRECT_STATUSES.has(status) && res.headers.location) {
          res.resume(); // drain without buffering redirect body
          finish(() => resolve({ status, headers: res.headers }));
          return;
        }

        const chunks: Buffer[] = [];
        let total = 0;
        res.on('data', (chunk: Buffer | string) => {
          const b = Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk);
          total += b.byteLength;
          if (total > maxBytes) {
            const err = new SsrfError('RESPONSE_TOO_LARGE', `outbound response exceeded maxBytes ${maxBytes}`);
            res.destroy();
            req.destroy();
            finish(() => reject(err));
            return;
          }
          chunks.push(b);
        });
        res.on('end', () => finish(() => resolve({ status, headers: res.headers, body: Buffer.concat(chunks) })));
        res.on('error', (err) => finish(() => reject(err)));
      });

      req.setTimeout(remainingMs, () => {
        req.destroy(new SsrfError('OUTBOUND_TIMEOUT', 'outbound request timed out'));
      });
      req.on('error', (err) => finish(() => reject(err)));
      if (body !== undefined) req.write(body);
      req.end();
    });

    if (REDIRECT_STATUSES.has(response.status) && response.headers.location) {
      if (hop >= maxRedirects) {
        throw new SsrfError('TOO_MANY_REDIRECTS', `redirect limit exceeded (maxRedirects=${maxRedirects})`);
      }
      const nextUrl = new URL(response.headers.location, url).toString();
      if (method !== 'GET' && method !== 'HEAD' && response.status !== 307 && response.status !== 308) {
        method = 'GET';
        body = undefined;
      }
      currentUrl = nextUrl; // Next loop iteration re-runs full assertSafeOutboundUrl on every hop.
      continue;
    }

    return {
      status: response.status,
      headers: response.headers as Record<string, string | string[] | undefined>,
      bodyBytes: response.body ?? new Uint8Array(0),
    };
  }

  throw new SsrfError('TOO_MANY_REDIRECTS', 'redirect limit exceeded');
}
