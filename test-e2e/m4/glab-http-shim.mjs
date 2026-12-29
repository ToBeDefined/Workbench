#!/usr/bin/env node
/**
 * Local-only `glab api` HTTP client shim driven by real GlabRunner child processes.
 * Translates `glab api` CLI arguments (--method, --raw-field/--field, --form file=@..., --input -,
 * --paginate --output ndjson, --hostname) into real HTTP requests against the local fake GitLab
 * HTTP server (FAKE_GITLAB_HTTP_BASE, 127.0.0.1 only — external hosts are refused).
 *
 * Never reads real glab config or macOS keychain, never sends telemetry, never touches network off loopback.
 */
import fs from 'node:fs';
import http from 'node:http';
import path from 'node:path';
import crypto from 'node:crypto';

const argv = process.argv.slice(2);

if (argv.includes('--version')) {
  process.stdout.write('glab 1.136.0 (offline-http-shim)\n');
  process.exit(0);
}

function parseArgs(args) {
  const out = {
    subcommand: null,
    endpoint: null,
    method: null,
    paginate: false,
    output: null,
    hostname: null,
    input: null,
    fields: [],
    forms: [],
    headers: [],
  };

  let i = 0;
  if (args[i] === 'api') {
    out.subcommand = 'api';
    i += 1;
  }

  for (; i < args.length; i += 1) {
    const a = args[i];
    const next = () => {
      const v = args[++i];
      if (v === undefined) throw new Error(`missing value for flag ${a}`);
      return v;
    };

    if (a === '--method' || a === '-X') out.method = next();
    else if (a.startsWith('--method=')) out.method = a.slice('--method='.length);
    else if (a === '--paginate') out.paginate = true;
    else if (a === '--output') out.output = next();
    else if (a.startsWith('--output=')) out.output = a.slice('--output='.length);
    else if (a === '--hostname') out.hostname = next();
    else if (a.startsWith('--hostname=')) out.hostname = a.slice('--hostname='.length);
    else if (a === '--input') out.input = next();
    else if (a.startsWith('--input=')) out.input = a.slice('--input='.length);
    else if (a === '--field' || a === '-F' || a === '--raw-field' || a === '-f') out.fields.push(next());
    else if (a.startsWith('--field=')) out.fields.push(a.slice('--field='.length));
    else if (a.startsWith('--raw-field=')) out.fields.push(a.slice('--raw-field='.length));
    else if (a === '--form') out.forms.push(next());
    else if (a.startsWith('--form=')) out.forms.push(a.slice('--form='.length));
    else if (a === '--header' || a === '-H') out.headers.push(next());
    else if (a === '-i' || a === '--include') { /* ignore include flag */ }
    else if (a.startsWith('-')) {
      // Unknown flag ignored safely; never concatenated into shell strings.
    } else if (out.endpoint === null) {
      out.endpoint = a;
    }
  }
  return out;
}

function readAllStdin() {
  return new Promise((resolve) => {
    const chunks = [];
    process.stdin.on('data', (c) => chunks.push(c));
    process.stdin.on('end', () => resolve(Buffer.concat(chunks)));
    process.stdin.on('error', () => resolve(Buffer.concat(chunks)));
    process.stdin.resume();
  });
}

function httpRequestOnce({ method, urlString, headers, bodyBuffer }) {
  return new Promise((resolve, reject) => {
    const u = new URL(urlString);
    if (u.hostname !== '127.0.0.1' && u.hostname !== 'localhost') {
      reject(new Error(`offline shim refuses non-loopback host: ${u.hostname}`));
      return;
    }
    const req = http.request(
      {
        protocol: u.protocol,
        hostname: u.hostname,
        port: u.port,
        method,
        path: u.pathname + u.search,
        headers: { ...(headers ?? {}), ...(bodyBuffer ? { 'content-length': String(bodyBuffer.length) } : {}) },
        timeout: 30_000,
      },
      (res) => {
        const chunks = [];
        res.on('data', (c) => chunks.push(c));
        res.on('end', () => resolve({
          statusCode: res.statusCode ?? 0,
          statusMessage: res.statusMessage ?? '',
          headers: res.headers,
          body: Buffer.concat(chunks),
        }));
      },
    );
    req.on('timeout', () => req.destroy(new Error('http request timeout')));
    req.on('error', reject);
    if (bodyBuffer && bodyBuffer.length > 0) req.write(bodyBuffer);
    req.end();
  });
}

async function main() {
  const opts = parseArgs(argv);
  if (opts.subcommand !== 'api' || !opts.endpoint) {
    process.stderr.write(`unsupported shim invocation: ${JSON.stringify(argv)}\n`);
    process.exit(2);
  }

  const base = process.env.FAKE_GITLAB_HTTP_BASE;
  if (!base || !base.startsWith('http://127.0.0.1:') && !base.startsWith('http://localhost:')) {
    process.stderr.write('FAKE_GITLAB_HTTP_BASE missing or not loopback HTTP\n');
    process.exit(2);
  }

  const expectHost = process.env.FAKE_GITLAB_EXPECT_HOSTNAME;
  if (expectHost && opts.hostname !== expectHost) {
    process.stderr.write(`hostname assertion failed: expected --hostname ${expectHost}, got ${String(opts.hostname)}\n`);
    process.exit(9);
  }

  const method = (opts.method ?? 'GET').toUpperCase();
  const baseNoSlash = base.replace(/\/+$/, '');
  const epClean = opts.endpoint.replace(/^\/+/, '');

  // Fields parsing (supports key=value and key[]=value).
  const scalarFields = {};
  const arrayFields = {};
  for (const f of opts.fields) {
    const eq = f.indexOf('=');
    if (eq < 0) continue;
    const k = f.slice(0, eq);
    const v = f.slice(eq + 1);
    if (k.endsWith('[]')) {
      const key = k.slice(0, -2);
      if (!arrayFields[key]) arrayFields[key] = [];
      arrayFields[key].push(v);
    } else {
      scalarFields[k] = v;
    }
  }

  const buildUrl = (pageNum) => {
    const u = new URL(`${baseNoSlash}/${epClean}`);
    if (method === 'GET' || method === 'HEAD') {
      for (const [k, v] of Object.entries(scalarFields)) u.searchParams.append(k, v);
      for (const [k, arr] of Object.entries(arrayFields)) {
        for (const item of arr) u.searchParams.append(k, item);
      }
    }
    if (opts.paginate) {
      if (!u.searchParams.has('per_page')) u.searchParams.set('per_page', '100');
      if (pageNum !== undefined) u.searchParams.set('page', String(pageNum));
    }
    return u.toString();
  };

  const extraHeaders = { 'user-agent': 'glab-offline-http-shim/1.0' };
  for (const h of opts.headers) {
    const idx = h.indexOf(':');
    if (idx > 0) extraHeaders[h.slice(0, idx).trim()] = h.slice(idx + 1).trim();
  }

  let bodyBuffer = null;
  if (opts.forms.length > 0) {
    const boundary = `----WbE2EBoundary${crypto.randomBytes(10).toString('hex')}`;
    const chunks = [];
    for (const form of opts.forms) {
      const eq = form.indexOf('=');
      if (eq <= 0) continue;
      const k = form.slice(0, eq);
      const v = form.slice(eq + 1);
      if (v.startsWith('@')) {
        const filePath = v.slice(1);
        const fileBytes = fs.readFileSync(filePath);
        const fname = path.basename(filePath);
        chunks.push(Buffer.from(`--${boundary}\r\nContent-Disposition: form-data; name="${k}"; filename="${fname}"\r\nContent-Type: application/octet-stream\r\n\r\n`));
        chunks.push(fileBytes);
        chunks.push(Buffer.from('\r\n'));
      } else {
        chunks.push(Buffer.from(`--${boundary}\r\nContent-Disposition: form-data; name="${k}"\r\n\r\n${v}\r\n`));
      }
    }
    chunks.push(Buffer.from(`--${boundary}--\r\n`));
    bodyBuffer = Buffer.concat(chunks);
    extraHeaders['content-type'] = `multipart/form-data; boundary=${boundary}`;
  } else if (opts.input !== null) {
    let text = '';
    if (opts.input === '-') text = (await readAllStdin()).toString('utf8');
    else text = fs.readFileSync(opts.input, 'utf8');
    let parsed = text.trim() ? JSON.parse(text) : {};
    if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) parsed = {};
    for (const [k, v] of Object.entries(scalarFields)) parsed[k] = v;
    bodyBuffer = Buffer.from(JSON.stringify(parsed), 'utf8');
    extraHeaders['content-type'] = 'application/json';
  } else if (method !== 'GET' && method !== 'HEAD' && (opts.forms.length > 0 || Object.keys(scalarFields).length > 0)) {
    bodyBuffer = Buffer.from(JSON.stringify(scalarFields), 'utf8');
    extraHeaders['content-type'] = 'application/json';
  }

  if (process.env.FAKE_GLAB_SHIM_LOG) {
    try {
      fs.appendFileSync(process.env.FAKE_GLAB_SHIM_LOG, JSON.stringify({
        method,
        endpoint: opts.endpoint,
        hostname: opts.hostname,
        paginate: opts.paginate,
        output: opts.output,
        hasForm: opts.forms.length > 0,
        hasInput: opts.input !== null,
      }) + '\n');
    } catch {
      // log best effort
    }
  }

  if (opts.paginate && opts.output === 'ndjson') {
    let page = 1;
    for (let guard = 0; guard < 50; guard += 1) {
      const res = await httpRequestOnce({ method, urlString: buildUrl(page), headers: extraHeaders, bodyBuffer });
      if (res.statusCode < 200 || res.statusCode >= 300) {
        process.stderr.write(`glab: HTTP ${res.statusCode} ${res.statusMessage}\n${res.body.toString('utf8')}\n`);
        process.exit(1);
      }
      const text = res.body.toString('utf8').trim();
      let items = [];
      if (text) {
        const parsed = JSON.parse(text);
        if (Array.isArray(parsed)) items = parsed;
        else if (parsed && Array.isArray(parsed.items)) items = parsed.items;
        else if (parsed && typeof parsed === 'object') items = [parsed];
      }
      for (const item of items) {
        process.stdout.write(JSON.stringify(item) + '\n');
      }
      const nextPageHeader = String(res.headers['x-next-page'] ?? '').trim();
      if (!nextPageHeader || nextPageHeader === '0' || items.length === 0) break;
      page = Number(nextPageHeader) || (page + 1);
    }
    process.exit(0);
  }

  const res = await httpRequestOnce({ method, urlString: buildUrl(undefined), headers: extraHeaders, bodyBuffer });
  if (res.statusCode < 200 || res.statusCode >= 300) {
    process.stderr.write(`glab: HTTP ${res.statusCode} ${res.statusMessage}\n${res.body.toString('utf8')}\n`);
    process.exit(1);
  }
  process.stdout.write(res.body);
  process.exit(0);
}

main().catch((err) => {
  process.stderr.write(`shim error: ${err instanceof Error ? err.message : String(err)}\n`);
  process.exit(1);
});
