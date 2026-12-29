export const WEB_API_PATHS = Object.freeze({
  exchange: '/api/v1/session/exchange',
  gates: '/api/v1/gates',
  gateResolve: '/api/v1/gates/:id/resolve',
  tasks: '/api/v1/tasks',
  taskCreate: '/api/v1/tasks',
  taskEvidence: '/api/v1/tasks/:id/evidence',
  events: '/api/v1/events',
});

export const WEB_API_ROUTES = WEB_API_PATHS;

const RESERVED_BODY_KEYS = new Set(['actorPrincipalId', 'accountId', 'ownerAccountId', 'principalId', 'scopes', 'role']);

export function sanitizeMutationBody(body) {
  if (!body || typeof body !== 'object' || Array.isArray(body)) return body;
  const out = {};
  for (const [key, value] of Object.entries(body)) {
    if (RESERVED_BODY_KEYS.has(key)) continue;
    out[key] = value;
  }
  return out;
}

export function resolvePathTemplate(template, params = {}) {
  if (typeof template !== 'string' || template.length === 0) throw new Error('route template required');
  return template.replace(/:([A-Za-z_][A-Za-z0-9_]*)/g, (_all, key) => {
    const val = params[key];
    if (val === undefined || val === null || String(val) === '') {
      throw new Error(`missing route parameter: ${key}`);
    }
    return encodeURIComponent(String(val));
  });
}

export function buildWebApiPath(key, params) {
  const template = WEB_API_PATHS[key];
  if (!template) throw new Error(`unknown web api route key: ${String(key)}`);
  return resolvePathTemplate(template, params);
}

export function extractFragmentToken(hash) {
  const raw = typeof hash === 'string' ? hash : '';
  const match = /[#&]t=([^&]+)/.exec(raw);
  if (!match || !match[1]) return null;
  try {
    return decodeURIComponent(match[1]);
  } catch {
    return match[1];
  }
}

export class ApiError extends Error {
  constructor(message, info = {}) {
    super(message);
    this.name = 'ApiError';
    this.status = info.status ?? 0;
    this.code = info.code ?? 'API_ERROR';
    this.body = info.body ?? null;
  }
}

function buildQueryString(query) {
  if (!query || typeof query !== 'object') return '';
  const parts = [];
  for (const [key, value] of Object.entries(query)) {
    if (value === undefined || value === null || value === '' || value === 'all') continue;
    parts.push(`${encodeURIComponent(key)}=${encodeURIComponent(String(value))}`);
  }
  return parts.length > 0 ? `?${parts.join('&')}` : '';
}

export function createApiClient({ fetchImpl, getCsrfToken, baseUrl = '', idempotencyKeyFn } = {}) {
  const doFetch = typeof fetchImpl === 'function' ? fetchImpl : (url, init) => globalThis.fetch(url, init);
  const prefix = typeof baseUrl === 'string' ? baseUrl.replace(/\/+$/, '') : '';
  const nextIdemKey = typeof idempotencyKeyFn === 'function'
    ? idempotencyKeyFn
    : () => (globalThis.crypto && typeof globalThis.crypto.randomUUID === 'function'
      ? globalThis.crypto.randomUUID()
      : `idem-${Date.now()}-${Math.random().toString(16).slice(2)}-${Math.random().toString(16).slice(2)}`);

  async function request(path, options = {}) {
    const method = String(options.method || 'GET').toUpperCase();
    const isSafe = method === 'GET' || method === 'HEAD';
    const headers = { Accept: 'application/json' };
    const init = { method, headers, credentials: 'same-origin' };

    if (!isSafe) {
      headers['Content-Type'] = 'application/json';
      if (!options.skipCsrf && typeof getCsrfToken === 'function') {
        const token = getCsrfToken();
        if (typeof token === 'string' && token.length > 0) headers['X-CSRF-Token'] = token;
      }
      if (!options.skipIdempotencyKey) {
        headers['Idempotency-Key'] = options.idempotencyKey || nextIdemKey();
      }
      if (options.body !== undefined) init.body = JSON.stringify(sanitizeMutationBody(options.body));
    } else if (options.body !== undefined) {
      headers['Content-Type'] = 'application/json';
      init.body = JSON.stringify(sanitizeMutationBody(options.body));
    }

    const url = `${prefix}${path}`;
    const res = await doFetch(url, init);
    const text = typeof res.text === 'function' ? await res.text() : '';
    let data = null;
    if (text) {
      try {
        data = JSON.parse(text);
      } catch {
        data = null;
      }
    }

    if (!res.ok) {
      const errObj = data && typeof data === 'object' && data.error && typeof data.error === 'object' ? data.error : null;
      const code = (errObj && errObj.code) || (data && data.code) || `HTTP_${res.status}`;
      const message = (errObj && errObj.message)
        || (data && (data.detail || data.title || data.message))
        || `Request failed (${res.status})`;
      throw new ApiError(message, { status: res.status, code, body: data });
    }

    return data;
  }

  return {
    request,
    exchange(token) {
      return request(WEB_API_PATHS.exchange, {
        method: 'POST',
        body: { token: String(token) },
        skipCsrf: true,
        skipIdempotencyKey: true,
      });
    },
    listGates(query) {
      return request(`${WEB_API_PATHS.gates}${buildQueryString(query)}`, { method: 'GET' });
    },
    resolveGate(id, choiceOrBody, opts) {
      let body;
      if (typeof choiceOrBody === 'string') {
        body = { choice: choiceOrBody };
        if (opts && typeof opts.note === 'string' && opts.note !== '') body.note = opts.note;
        if (opts && typeof opts.expectedRevision === 'number') body.expectedRevision = opts.expectedRevision;
      } else if (choiceOrBody && typeof choiceOrBody === 'object' && typeof choiceOrBody.choice === 'string') {
        body = { choice: choiceOrBody.choice };
        if (typeof choiceOrBody.note === 'string' && choiceOrBody.note !== '') body.note = choiceOrBody.note;
        if (typeof choiceOrBody.expectedRevision === 'number') body.expectedRevision = choiceOrBody.expectedRevision;
      } else {
        throw new Error('resolveGate requires a choice string');
      }
      const o = opts && typeof opts === 'object' ? opts : {};
      return request(resolvePathTemplate(WEB_API_PATHS.gateResolve, { id }), {
        method: 'POST',
        body,
        idempotencyKey: o.idempotencyKey,
      });
    },
    listTasks(query) {
      return request(`${WEB_API_PATHS.tasks}${buildQueryString(query)}`, { method: 'GET' });
    },
    createTask(input, opts) {
      return request(WEB_API_PATHS.taskCreate, {
        method: 'POST',
        body: input,
        idempotencyKey: opts && opts.idempotencyKey,
      });
    },
    getTaskEvidence(taskId) {
      return request(resolvePathTemplate(WEB_API_PATHS.taskEvidence, { id: taskId }), { method: 'GET' });
    },
    buildPath(name, params) {
      return `${prefix}${resolvePathTemplate(WEB_API_PATHS[name], params)}`;
    },
  };
}
