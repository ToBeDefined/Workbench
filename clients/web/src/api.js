export const WEB_API_PATHS = Object.freeze({
  exchange: '/api/v1/session/exchange',
  gates: '/api/v1/gates',
  gateResolve: '/api/v1/gates/:id/resolve',
  tasks: '/api/v1/tasks',
});

// Alias matching the contract constant naming convention; kept as the exact same frozen map.
export const WEB_API_ROUTES = WEB_API_PATHS;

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

export function createApiClient({ fetchImpl, getCsrfToken, baseUrl = '' } = {}) {
  const doFetch = typeof fetchImpl === 'function' ? fetchImpl : (url, init) => globalThis.fetch(url, init);
  const prefix = typeof baseUrl === 'string' ? baseUrl.replace(/\/+$/, '') : '';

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
        headers['Idempotency-Key'] = options.idempotencyKey || globalThis.crypto.randomUUID();
      }
      if (options.body !== undefined) init.body = JSON.stringify(options.body);
    } else if (options.body !== undefined) {
      headers['Content-Type'] = 'application/json';
      init.body = JSON.stringify(options.body);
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
      const message = (errObj && errObj.message) || (data && data.message) || `Request failed (${res.status})`;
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
    listGates() {
      return request(WEB_API_PATHS.gates, { method: 'GET' });
    },
    resolveGate(id, choiceOrBody, opts) {
      let body;
      if (typeof choiceOrBody === 'string') {
        body = { choice: choiceOrBody };
        if (opts && typeof opts.note === 'string' && opts.note !== '') body.note = opts.note;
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
    listTasks() {
      return request(WEB_API_PATHS.tasks, { method: 'GET' });
    },
    buildPath(name, params) {
      return `${prefix}${resolvePathTemplate(WEB_API_PATHS[name], params)}`;
    },
  };
}
