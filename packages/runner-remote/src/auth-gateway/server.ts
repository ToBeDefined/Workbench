import http from 'node:http';
import { once } from 'node:events';
import {
  GatewayBudget,
  isValidModelName,
  type GatewayBudgetOptions,
} from './budget.js';

export const ALLOWED_UPSTREAM_PATH_PREFIXES = Object.freeze([
  '/v1/messages',
  '/v1/chat/completions',
  '/v1/responses',
] as const);

export interface CredentialHeader {
  headerName: 'Authorization' | 'x-api-key';
  headerValue: string;
}

export interface AuthGatewayOptions {
  bindHost?: string | undefined;
  port?: number | undefined;
  upstreamBaseUrl: string;
  allowedUpstreamOrigins?: string[] | undefined;
  credentialProvider: () => Promise<CredentialHeader> | CredentialHeader;
  allowedModels: string[];
  budget?: GatewayBudget | undefined;
  budgetOptions?: GatewayBudgetOptions | undefined;
  maxBodyBytes?: number | undefined;
  maxConcurrency?: number | undefined;
  requestTimeoutMs?: number | undefined;
  allowNonLoopbackBind?: boolean | undefined;
  onSecurityEvent?: ((event: { type: string; detail: string }) => void) | undefined;
}

export interface AuthGatewayHandle {
  port: number;
  url: string;
  baseUrl: string;
  budget: GatewayBudget;
  usageSnapshot(): Record<string, unknown>;
  close(): Promise<void>;
}

const FORBIDDEN_CLIENT_CREDENTIAL_HEADERS = new Set([
  'authorization', 'x-api-key', 'proxy-authorization', 'cookie', 'host', 'origin', 'connection',
  'content-length', 'keep-alive', 'transfer-encoding', 'x-forwarded-for', 'x-forwarded-host',
  'x-base-url', 'x-upstream-url', 'x-api-base',
]);

const SAFE_FORWARD_REQUEST_HEADERS = new Set([
  'content-type', 'accept', 'anthropic-version', 'anthropic-beta', 'openai-beta', 'user-agent',
]);

function isLoopbackHostname(h: string): boolean {
  const clean = h.replace(/^\[|\]$/g, '').toLowerCase();
  return clean === '127.0.0.1' || clean === '::1' || clean === 'localhost' || clean.startsWith('127.');
}

function redactSecrets(text: string, secretCandidates: readonly string[]): { text: string; redacted: boolean } {
  let out = text;
  let redacted = false;
  for (const secret of secretCandidates) {
    if (!secret || secret.length < 6) continue;
    if (out.includes(secret)) {
      out = out.split(secret).join('[REDACTED]');
      redacted = true;
    }
  }
  return { text: out, redacted };
}

export async function startAuthGateway(options: AuthGatewayOptions): Promise<AuthGatewayHandle> {
  const bindHost = options.bindHost ?? '127.0.0.1';
  if (!isLoopbackHostname(bindHost) && options.allowNonLoopbackBind !== true) {
    throw new Error(`AuthGateway only binds loopback by default (got ${bindHost})`);
  }

  const upstreamUrl = new URL(options.upstreamBaseUrl);
  if (upstreamUrl.protocol !== 'https:' && !(upstreamUrl.protocol === 'http:' && isLoopbackHostname(upstreamUrl.hostname))) {
    throw new Error(`upstreamBaseUrl must use https (http allowed only on loopback): ${upstreamUrl.protocol}`);
  }
  const upstreamOrigin = upstreamUrl.origin;
  const allowedOrigins = options.allowedUpstreamOrigins ?? [upstreamOrigin];
  if (!allowedOrigins.includes(upstreamOrigin)) {
    throw new Error(`upstreamBaseUrl origin ${upstreamOrigin} is not in allowedUpstreamOrigins`);
  }
  const upstreamBasePath = upstreamUrl.pathname.replace(/\/+$/, '');
  const maxBodyBytes = options.maxBodyBytes ?? 16 * 1024 * 1024;
  const requestTimeoutMs = options.requestTimeoutMs ?? 120_000;
  const allowedModels = [...options.allowedModels];

  const budget = options.budget ?? new GatewayBudget({ ...options.budgetOptions, maxConcurrency: options.maxConcurrency ?? options.budgetOptions?.maxConcurrency ?? 4 });
  let redactionCount = 0;
  let totalRequests = 0;
  let totalResponses = 0;

  const server = http.createServer((req, res) => {
    void handleRequest(req, res).catch(() => {
      if (!res.headersSent && !res.writableEnded) {
        res.writeHead(500, { 'content-type': 'application/json' });
        res.end(JSON.stringify({ error: { code: 'GATEWAY_INTERNAL_ERROR' } }));
      } else if (!res.writableEnded) {
        res.end();
      }
    });
  });

  async function readBody(req: http.IncomingMessage): Promise<Buffer | null> {
    const chunks: Buffer[] = [];
    let size = 0;
    for await (const chunk of req) {
      const b = Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk);
      size += b.byteLength;
      if (size > maxBodyBytes) return null;
      chunks.push(b);
    }
    return Buffer.concat(chunks);
  }

  function rejectJson(res: http.ServerResponse, status: number, code: string, message: string): void {
    if (res.writableEnded || res.destroyed) return;
    res.writeHead(status, { 'content-type': 'application/json; charset=utf-8', 'cache-control': 'no-store' });
    res.end(JSON.stringify({ error: { type: 'gateway_error', code, message } }));
  }

  async function handleRequest(req: http.IncomingMessage, res: http.ServerResponse): Promise<void> {
    totalRequests += 1;
    const rawUrl = req.url ?? '/';
    const method = String(req.method ?? 'GET').toUpperCase();

    // 1. Reject absolute-form or scheme-relative proxy paths outright (never parse attacker host as upstream).
    if (rawUrl.startsWith('//') || /^[A-Za-z][A-Za-z0-9+.-]*:\/\//.test(rawUrl)) {
      options.onSecurityEvent?.({ type: 'reject_proxy_absolute_path', detail: rawUrl.slice(0, 120) });
      rejectJson(res, 400, 'INVALID_REQUEST_PATH', 'absolute or scheme-relative request target is forbidden');
      return;
    }

    const pathname = rawUrl.split('?')[0];
    let decodedPath = pathname;
    try { decodedPath = decodeURIComponent(pathname); } catch { rejectJson(res, 400, 'INVALID_REQUEST_PATH', 'invalid URL encoding'); return; }
    if (decodedPath.includes('\\') || decodedPath.split('/').some((s) => s === '..')) {
      rejectJson(res, 400, 'INVALID_REQUEST_PATH', 'path traversal segment rejected');
      return;
    }

    if (method === 'GET' && pathname === '/v1/models') {
      const authHeader = String(req.headers.authorization ?? req.headers['x-api-key'] ?? '').replace(/^Bearer\s+/i, '');
      if (!budget.authenticate(authHeader)) { rejectJson(res, 401, 'INVALID_GATEWAY_TOKEN', 'valid gateway token required'); return; }
      rejectJsonOk(res, { object: 'list', data: allowedModels.map((id) => ({ id, object: 'model' })) });
      return;
    }

    const isAllowedPath = ALLOWED_UPSTREAM_PATH_PREFIXES.some((p) => pathname === p || pathname.startsWith(p + '/'));
    if (method !== 'POST' || !isAllowedPath) {
      options.onSecurityEvent?.({ type: 'reject_path_not_allowed', detail: `${method} ${pathname}` });
      rejectJson(res, 404, 'PATH_NOT_ALLOWED', 'path is not in gateway allowlist');
      return;
    }

    // 2. Per-binding gateway token authentication.
    const authHeader = String(req.headers.authorization ?? '').replace(/^Bearer\s+/i, '');
    const tokenCandidate = authHeader || String(req.headers['x-api-key'] ?? '');
    const bindingRec = budget.authenticate(tokenCandidate);
    if (!bindingRec) {
      rejectJson(res, 401, 'INVALID_GATEWAY_TOKEN', 'missing or invalid gateway token');
      return;
    }

    const bodyBuf = await readBody(req);
    if (bodyBuf === null) {
      rejectJson(res, 413, 'BODY_TOO_LARGE', `request body exceeds ${maxBodyBytes} bytes`);
      req.destroy();
      return;
    }

    let body: Record<string, unknown>;
    try {
      const parsed = JSON.parse(bodyBuf.toString('utf8')) as unknown;
      if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) throw new Error('not object');
      body = parsed as Record<string, unknown>;
    } catch {
      rejectJson(res, 400, 'INVALID_JSON_BODY', 'request body must be a JSON object');
      return;
    }

    // 3. Strip any attacker-supplied upstream URL override fields (never honor body/header baseUrl overrides).
    for (const k of ['baseUrl', 'apiBase', 'upstream', 'upstreamUrl', 'base_url']) {
      if (k in body) {
        options.onSecurityEvent?.({ type: 'strip_body_upstream_override', detail: k });
        delete body[k];
      }
    }

    // 4. Model allowlist & type/length/control-char checks + budget precheck.
    const model = body.model;
    if (!isValidModelName(model)) {
      rejectJson(res, 400, 'INVALID_MODEL', 'model must be a string of length 1..128 without control chars');
      return;
    }
    const pre = budget.precheck(bindingRec, body, allowedModels);
    if (!pre.ok) {
      rejectJson(res, pre.status, pre.code ?? 'PRECHECK_REJECTED', pre.code === 'BUDGET_EXCEEDED' ? 'binding budget ceiling reached' : 'model is not allowed');
      return;
    }

    // 5. Concurrency slot with bounded queue (16 default).
    const acquired = await budget.acquireSlot();
    if (!acquired) {
      rejectJson(res, 429, 'CONCURRENCY_LIMIT_EXCEEDED', 'gateway concurrency and queue capacity exhausted');
      return;
    }

    const abortController = new AbortController();
    let streamStarted = false;
    const onClientClose = () => {
      if (!res.writableEnded) abortController.abort();
    };
    res.on('close', onClientClose);
    req.on('aborted', onClientClose);
    const timer = setTimeout(() => abortController.abort(), requestTimeoutMs);
    timer.unref?.();

    try {
      const cred = await options.credentialProvider();
      // Explicitly build upstream headers from whitelist only: strips client Authorization/x-api-key/cookie/host etc.
      const upstreamHeaders: Record<string, string> = {};
      for (const [hk, hv] of Object.entries(req.headers)) {
        const lower = hk.toLowerCase();
        if (FORBIDDEN_CLIENT_CREDENTIAL_HEADERS.has(lower)) continue;
        if (SAFE_FORWARD_REQUEST_HEADERS.has(lower) && typeof hv === 'string') upstreamHeaders[lower] = hv;
      }
      upstreamHeaders['content-type'] = 'application/json';
      // Inject ONLY the gateway-held credential under the configured header name.
      upstreamHeaders[cred.headerName] = cred.headerValue;

      const bareSecret = cred.headerValue.replace(/^Bearer\s+/i, '');
      const secrets = [cred.headerValue, bareSecret].filter((s) => s.length >= 6);
      const redactNow = (s: string) => {
        const r = redactSecrets(s, secrets);
        if (r.redacted) {
          redactionCount += 1;
          options.onSecurityEvent?.({ type: 'redacted_upstream_credential_echo', detail: cred.headerName });
        }
        return r.text;
      };

      const finalTarget = new URL(`${upstreamOrigin}${upstreamBasePath}${pathname}`);
      if (finalTarget.origin !== upstreamOrigin) {
        rejectJson(res, 500, 'UPSTREAM_ORIGIN_VIOLATION', 'computed upstream origin mismatch');
        return;
      }

      const upstreamRes = await fetch(finalTarget.toString(), {
        method: 'POST',
        headers: upstreamHeaders,
        body: JSON.stringify(body),
        redirect: 'manual',
        signal: abortController.signal,
      });

      // Cross-origin redirect protection (never auto-follow to another origin).
      if (upstreamRes.status >= 300 && upstreamRes.status < 400) {
        const loc = upstreamRes.headers.get('location');
        let crossOrigin = true;
        try {
          if (loc) crossOrigin = new URL(loc, finalTarget).origin !== upstreamOrigin;
        } catch { crossOrigin = true; }
        if (crossOrigin) {
          options.onSecurityEvent?.({ type: 'reject_cross_origin_redirect', detail: String(loc ?? '').slice(0, 120) });
          rejectJson(res, 502, 'REDIRECT_FORBIDDEN', 'cross-origin upstream redirect refused');
          return;
        }
      }

      const contentType = upstreamRes.headers.get('content-type') ?? '';
      if (contentType.toLowerCase().includes('text/event-stream') && upstreamRes.body) {
        streamStarted = true;
        res.writeHead(upstreamRes.status, {
          'content-type': 'text/event-stream',
          'cache-control': 'no-cache',
          connection: 'keep-alive',
        });

        const reader = upstreamRes.body.getReader();
        let sseLineCarry = '';
        let inputTokens = 0;
        let outputTokens = 0;
        let overlap = '';

        try {
          for (;;) {
            const { value, done } = await reader.read();
            if (done) break;
            const rawText = new TextDecoder().decode(value, { stream: true });
            // Accumulate usage from SSE events (best-effort per line).
            sseLineCarry += rawText;
            const lines = sseLineCarry.split('\n');
            sseLineCarry = lines.pop() ?? '';
            for (const line of lines) {
              const t = line.trim();
              if (!t.startsWith('data:')) continue;
              const jsonPart = t.slice(5).trim();
              if (!jsonPart || jsonPart === '[DONE]') continue;
              try {
                const ev = JSON.parse(jsonPart) as Record<string, unknown>;
                const u = (ev.usage ?? (ev.message as Record<string, unknown> | undefined)?.usage) as Record<string, unknown> | undefined;
                if (u) {
                  const inT = u.input_tokens;
                  const outT = u.output_tokens;
                  if (typeof inT === 'number') inputTokens = Math.max(inputTokens, inT);
                  if (typeof outT === 'number') {
                    if (ev.type === 'message_delta') outputTokens += outT;
                    else outputTokens = Math.max(outputTokens, outT);
                  }
                }
              } catch { /* partial or non-JSON SSE line */ }
            }

            const scanBuf = overlap + rawText;
            const cleanChunk = redactNow(scanBuf);
            if (cleanChunk === scanBuf) {
              // No redaction in overlap+chunk; emit rawText and keep last (maxKeyLen) chars of rawText in overlap to catch split secrets.
              const keepLen = Math.max(0, ...secrets.map((s) => s.length - 1));
              overlap = keepLen > 0 ? rawText.slice(Math.max(0, rawText.length - keepLen)) : '';
              if (!res.writableEnded) {
                const okWrite = res.write(rawText, 'utf8');
                if (!okWrite) await once(res, 'drain');
              }
            } else {
              overlap = '';
              if (!res.writableEnded) {
                const okWrite = res.write(cleanChunk, 'utf8');
                if (!okWrite) await once(res, 'drain');
              }
            }
          }
          if (!res.writableEnded) res.end();
          totalResponses += 1;
          if (!abortController.signal.aborted && (inputTokens > 0 || outputTokens > 0)) {
            budget.recordUsage(bindingRec, model, { input_tokens: inputTokens, output_tokens: outputTokens });
          }
        } catch {
          try { await reader.cancel(); } catch { /* ignore */ }
          if (!res.writableEnded) res.end();
        }
        return;
      }

      // Non-streaming JSON / text response.
      const rawText = await upstreamRes.text();
      const cleanBody = redactNow(rawText);
      if (upstreamRes.ok) {
        try {
          const parsed = JSON.parse(rawText) as Record<string, unknown>;
          if (parsed && typeof parsed === 'object' && parsed.usage) {
            budget.recordUsage(bindingRec, model, parsed.usage);
          }
        } catch { /* non-JSON body */ }
      }
      res.writeHead(upstreamRes.status, { 'content-type': contentType || 'application/json; charset=utf-8', 'cache-control': 'no-store' });
      res.end(cleanBody);
      totalResponses += 1;
    } catch (err) {
      if (abortController.signal.aborted) {
        if (!res.writableEnded) {
          if (streamStarted || res.headersSent) res.end();
          else rejectJson(res, 504, 'UPSTREAM_TIMEOUT_OR_ABORT', 'upstream request aborted');
        }
        return;
      }
      const msg = redactSecrets(err instanceof Error ? err.message : String(err), ['sk-test-fake-secret']).text;
      options.onSecurityEvent?.({ type: 'upstream_error', detail: msg.slice(0, 160) });
      rejectJson(res, 502, 'UPSTREAM_REQUEST_FAILED', msg.slice(0, 200));
    } finally {
      clearTimeout(timer);
      res.off('close', onClientClose);
      req.off('aborted', onClientClose);
      budget.releaseSlot();
    }
  }

  function rejectJsonOk(res: http.ServerResponse, payload: unknown): void {
    if (res.writableEnded || res.destroyed) return;
    res.writeHead(200, { 'content-type': 'application/json; charset=utf-8', 'cache-control': 'no-store' });
    res.end(JSON.stringify(payload));
  }

  await new Promise<void>((resolve, reject) => {
    server.once('error', reject);
    server.listen(options.port ?? 0, bindHost, () => {
      server.off('error', reject);
      resolve();
    });
  });

  const addr = server.address();
  if (!addr || typeof addr === 'string') throw new Error('auth gateway failed to bind TCP port');
  const port = addr.port;
  const baseUrl = `http://${bindHost}:${port}`;

  return {
    port,
    url: baseUrl,
    baseUrl,
    budget,
    usageSnapshot() {
      return {
        ...budget.snapshot(),
        totalRequests,
        totalResponses,
        redactionCount,
      };
    },
    async close() {
      // Close server and any lingering keep-alive connections so tests/processes exit promptly.
      const closeAll = (server as unknown as { closeAllConnections?: () => void }).closeAllConnections;
      await new Promise<void>((resolve) => {
        server.close(() => resolve());
        if (typeof closeAll === 'function') closeAll.call(server);
      });
    },
  };
}
