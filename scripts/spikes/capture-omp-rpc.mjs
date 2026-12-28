#!/usr/bin/env node
/**
 * Spike M0-OMP-01: capture real omp 19.8.15 RPC wire frames for 8 scenarios.
 *
 * Modes:
 *   (default) / --dry-run     Print plan only. Never spawns omp or opens sockets.
 *   --check-fixtures          Offline validation of fixtures on disk (NDJSON parse, shape coverage, redaction).
 *   --execute-local-mock      Real omp binary + local 127.0.0.1 OpenAI-compatible mock server (USD $0, no external LLM).
 *   --execute                 Real model capture; refuses unless WB_RUN_LIVE_MODEL_TESTS=1 and explicit endpoint env.
 *   --self-test               Offline test of cost/env guards, chunk state machine and fixture validator.
 *
 * Options: --omp <absPath>  --out-dir <dir>  --help
 */
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import http from 'node:http';
import { spawn, spawnSync, execFileSync } from 'node:child_process';
import { StringDecoder } from 'node:string_decoder';
import { fileURLToPath } from 'node:url';

const SCRIPT_PATH = fileURLToPath(import.meta.url);
const REPO_ROOT = path.resolve(path.dirname(SCRIPT_PATH), '..', '..');
const DEFAULT_FIXTURE_DIR = path.join(REPO_ROOT, 'packages', 'testkit', 'fixtures', 'omp-19.8.15');

const MAX_COST_PER_SCENARIO_USD = '0.5';
const MAX_TIME_PER_SCENARIO = '10m';
const TOTAL_BUDGET_CAP_USD = 2;
const LIVE_MODEL_ENV = 'WB_RUN_LIVE_MODEL_TESTS';

const MAX_FRAME_BYTES = 1024 * 1024; // eT = 1 MiB
const MAX_REASSEMBLED_BYTES = 64 * 1024 * 1024; // Z_ = 64 MiB
const CHUNK_BYTES = 256 * 1024; // d = 256 KiB
const CHUNK_SEQUENCE_TIMEOUT_MS = 60_000;

const FIXTURE_FORMAT_VERSION = 1;

const SECRET_PATTERNS = [
  /\bsk-[A-Za-z0-9_]{12,}/g,
  /\bglpat-[A-Za-z0-9_-]{10,}/g,
  /\beyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}/g,
];

const SCENARIOS = [
  { id: '01-ready-handshake', file: '01-ready-handshake.jsonl', title: 'ready + negotiate_protocol v2 handshake' },
  { id: '02-prompt-settled', file: '02-prompt-settled.jsonl', title: 'plain prompt ack, prompt_result(sessionSettled=true), session_settled' },
  { id: '03-background-wake', file: '03-background-wake.jsonl', title: 'bash auto-background -> prompt_result(sessionSettled=false) -> wake -> session_settled' },
  { id: '04-host-tools', file: '04-host-tools.jsonl', title: 'set_host_tools + host_tool_update/result + abort host_tool_cancel' },
  { id: '05-host-uri', file: '05-host-uri.jsonl', title: 'set_host_uri_schemes wb + read(wb://probe/doc) host_uri_request/result' },
  { id: '06-ask-dialog', file: '06-ask-dialog.jsonl', title: 'set_ask_dialog ui.askDialog method=ask + built-in ask tool method=form' },
  { id: '07-approval-select', file: '07-approval-select.jsonl', title: 'always-ask bash approval select Approve and Deny' },
  { id: '08-large-frame-chunk', file: '08-large-frame-chunk.jsonl', title: '>1 MiB frame rpc_chunk base64 reassembly under protocol v2' },
];

function parseArgs(argv) {
  const opts = {
    mode: 'dry-run',
    omp: process.env.WB_OMP_BIN || '',
    outDir: DEFAULT_FIXTURE_DIR,
    help: false,
  };
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    if (a === '--dry-run') opts.mode = 'dry-run';
    else if (a === '--check-fixtures') opts.mode = 'check-fixtures';
    else if (a === '--execute-local-mock' || a === '--execute-local') opts.mode = 'execute-local-mock';
    else if (a === '--execute') opts.mode = 'execute';
    else if (a === '--self-test') opts.mode = 'self-test';
    else if (a === '--omp') {
      opts.omp = argv[++i] || '';
      if (!opts.omp) throw new Error('--omp requires a path');
    } else if (a === '--out-dir') {
      opts.outDir = path.resolve(argv[++i] || '');
      if (!opts.outDir) throw new Error('--out-dir requires a non-empty path');
    } else if (a === '--help' || a === '-h') opts.help = true;
    else throw new Error(`Unknown argument: ${a}`);
  }
  return opts;
}

function printHelp() {
  process.stdout.write('Usage: node scripts/spikes/capture-omp-rpc.mjs [mode] [--omp <path>] [--out-dir <dir>]\n\n');
  for (const line of [
    'Modes (default: --dry-run):',
    '  --dry-run               Print the 8-scenario plan and safety guards without starting omp.',
    '  --check-fixtures        Offline-verify committed fixture NDJSON files and meta.json.',
    '  --execute-local-mock    Record real omp binary against a loopback OpenAI mock server (USD $0).',
    '  --execute               Record against a real OpenAI-compatible endpoint (requires WB_RUN_LIVE_MODEL_TESTS=1,',
    '                          WB_LIVE_MODEL_BASE_URL, WB_LIVE_MODEL_ID; optional WB_LIVE_MODEL_API_KEY).',
    '  --self-test             Offline unit tests for guards, chunk reassembly and redaction.',
  ]) process.stdout.write(line + '\n');
}

// ---------------------------------------------------------------------------
// Guards & command builders
// ---------------------------------------------------------------------------

export function assertLiveModelAllowed(env) {
  if (env[LIVE_MODEL_ENV] !== '1') {
    const err = new Error(`Refusing real model execution: ${LIVE_MODEL_ENV}=1 is required (default is --dry-run; no model request was sent).`);
    err.exitCode = 2;
    throw err;
  }
}

export function resolveLiveModelConfig(env) {
  assertLiveModelAllowed(env);
  const baseUrl = env.WB_LIVE_MODEL_BASE_URL || '';
  const modelId = env.WB_LIVE_MODEL_ID || '';
  if (!/^https?:\/\//.test(baseUrl) || !modelId) {
    const err = new Error('Live model mode also requires WB_LIVE_MODEL_BASE_URL (http/https) and WB_LIVE_MODEL_ID (use a cheap model); nothing was spawned.');
    err.exitCode = 2;
    throw err;
  }
  return { baseUrl, modelId, apiKey: env.WB_LIVE_MODEL_API_KEY || '' };
}

export function buildOmpArgs({ mode = 'rpc', sessionDir, modelSelector, overlayPath, extraArgs = [] }) {
  return [
    '--mode', mode,
    '--model', modelSelector,
    '--session-dir', sessionDir,
    '--no-session',
    '--no-skills',
    '--no-lsp',
    '--no-context-files',
    '--no-title',
    '--offline',
    '--max-cost', MAX_COST_PER_SCENARIO_USD,
    '--max-time', MAX_TIME_PER_SCENARIO,
    ...(overlayPath ? ['--config', overlayPath] : []),
    ...extraArgs,
  ];
}

function resolveOmpBinary(explicit) {
  const candidates = [];
  if (explicit) candidates.push(explicit);
  candidates.push(path.join(os.homedir(), 'Library', 'Application Support', 'Tern', 'omp', 'bin', 'omp'));
  for (const dir of (process.env.PATH || '').split(path.delimiter).filter(Boolean)) {
    candidates.push(path.join(dir, 'omp'));
  }
  for (const c of candidates) {
    try {
      if (!path.isAbsolute(c)) continue;
      const st = fs.statSync(c);
      if (!st.isFile()) continue;
      fs.accessSync(c, fs.constants.X_OK);
      const real = fs.realpathSync(c);
      const ver = execFileSync(real, ['--version'], {
        encoding: 'utf8',
        timeout: 15_000,
        env: { PATH: process.env.PATH || '/usr/bin:/bin', HOME: os.tmpdir(), LANG: 'en_US.UTF-8' },
      }).trim();
      return { path: c, realPath: real, version: ver.split('\n')[0].trim() };
    } catch {
      // try next candidate
    }
  }
  throw new Error(`omp binary not found or not executable (tried ${candidates.length} candidates). Pass --omp <absPath>.`);
}

// ---------------------------------------------------------------------------
// Redaction / sanitization
// ---------------------------------------------------------------------------

function buildSanitizer(literalReplacements) {
  const literalPairs = literalReplacements
    .filter(([from, to]) => from && typeof from === 'string' && from !== to)
    .sort((a, b) => b[0].length - a[0].length);

  const secretValues = [];
  for (const [k, v] of Object.entries(process.env)) {
    if (v && v.length >= 8 && /(KEY|TOKEN|SECRET|PASSWORD|CREDENTIAL)/i.test(k)) secretValues.push(v);
  }

  function sanitizeString(s) {
    let out = s;
    for (const secret of secretValues) {
      if (out.includes(secret)) out = out.split(secret).join('<REDACTED>');
    }
    for (const [from, to] of literalPairs) {
      if (out.includes(from)) out = out.split(from).join(to);
    }
    for (const re of SECRET_PATTERNS) out = out.replace(re, '<REDACTED>');
    return out;
  }

  function walk(v, depth = 0) {
    if (depth > 80) return '<MAX_DEPTH>';
    if (typeof v === 'string') return sanitizeString(v);
    if (Array.isArray(v)) return v.map((x) => walk(x, depth + 1));
    if (v && typeof v === 'object') {
      const o = {};
      for (const [k, val] of Object.entries(v)) o[sanitizeString(k)] = walk(val, depth + 1);
      return o;
    }
    return v;
  }
  return walk;
}

function assertRedactedText(rawText, label, realHome) {
  const problems = [];
  for (const re of SECRET_PATTERNS) {
    if (new RegExp(re.source).test(rawText)) problems.push(`matches secret pattern ${re.source}`);
  }
  if (rawText.includes('/Users/')) problems.push('contains /Users/ absolute path');
  if (realHome && rawText.includes(realHome)) problems.push('contains real os.homedir() path');
  if (problems.length) throw new Error(`${label}: redaction check failed: ${problems.join('; ')}`);
}

// ---------------------------------------------------------------------------
// Loopback mock OpenAI server (zero external calls)
// ---------------------------------------------------------------------------

function sseWrite(res, chunks) {
  res.writeHead(200, {
    'content-type': 'text/event-stream',
    'cache-control': 'no-cache',
    connection: 'keep-alive',
  });
  for (const c of chunks) res.write(`data: ${JSON.stringify(c)}\n\n`);
  res.write('data: [DONE]\n\n');
  res.end();
}

function makeChunkBuilder() {
  let counter = 0;
  const base = (id, delta, finishReason = null, usage) => ({
    id,
    object: 'chat.completion.chunk',
    created: 1_790_000_000,
    model: 'demo',
    choices: [{ index: 0, delta, finish_reason: finishReason }],
    ...(usage ? { usage } : {}),
  });
  return {
    text(text, { slice = 16384 } = {}) {
      const id = `chatcmpl-mock-${++counter}`;
      const parts = [];
      for (let i = 0; i < text.length; i += slice) parts.push(text.slice(i, i + slice));
      const completionTokens = Math.ceil(text.length / 4);
      return [
        base(id, { role: 'assistant', content: '' }),
        ...parts.map((p) => base(id, { content: p })),
        base(id, {}, 'stop'),
        base(id, {}, null, { prompt_tokens: 80, completion_tokens: completionTokens, total_tokens: 80 + completionTokens }),
      ];
    },
    tool(name, args) {
      const id = `chatcmpl-mock-${++counter}`;
      return [
        base(id, { role: 'assistant', content: '' }),
        base(id, {
          tool_calls: [{
            index: 0,
            id: `call_mock_${counter}_0`,
            type: 'function',
            function: { name, arguments: JSON.stringify(args) },
          }],
        }),
        base(id, {}, 'tool_calls'),
        base(id, {}, null, { prompt_tokens: 80, completion_tokens: 24, total_tokens: 104 }),
      ];
    },
  };
}

async function startMockModelServer() {
  const cb = makeChunkBuilder();
  let replyQueue = [{ kind: 'text', text: 'OK.' }];
  let cursor = 0;
  let chatRequestCount = 0;

  const server = http.createServer(async (req, res) => {
    try {
      const url = new URL(req.url || '/', 'http://127.0.0.1');
      if (req.method === 'GET' && url.pathname.endsWith('/models')) {
        res.writeHead(200, { 'content-type': 'application/json' });
        res.end(JSON.stringify({ object: 'list', data: [{ id: 'demo', object: 'model', owned_by: 'demo' }] }));
        return;
      }
      if (req.method === 'POST' && url.pathname.endsWith('/chat/completions')) {
        let body = '';
        for await (const chunk of req) body += chunk;
        chatRequestCount++;
        const reply = replyQueue[Math.min(cursor, replyQueue.length - 1)] ?? { kind: 'text', text: 'OK.' };
        cursor++;
        if (reply.kind === 'tool') sseWrite(res, cb.tool(reply.name, reply.args));
        else sseWrite(res, cb.text(reply.text ?? 'OK.', reply.opts));
        return;
      }
      res.writeHead(404, { 'content-type': 'application/json' });
      res.end(JSON.stringify({ error: { message: 'not found', type: 'not_found' } }));
    } catch (e) {
      res.writeHead(500, { 'content-type': 'application/json' });
      res.end(JSON.stringify({ error: { message: String(e?.message || e), type: 'server_error' } }));
    }
  });

  await new Promise((resolve, reject) => {
    server.once('error', reject);
    server.listen(0, '127.0.0.1', resolve);
  });
  const port = server.address().port;
  return {
    url: `http://127.0.0.1:${port}/v1`,
    port,
    setReplies(replies) {
      replyQueue = replies.length ? replies : [{ kind: 'text', text: 'OK.' }];
      cursor = 0;
    },
    resetRequestCount() {
      chatRequestCount = 0;
      cursor = 0;
    },
    getChatRequestCount() {
      return chatRequestCount;
    },
    async close() {
      server.closeAllConnections?.();
      await new Promise((resolve) => server.close(() => resolve()));
    },
  };
}

function writeModelsYml(homeDir, { baseUrl, modelId, apiKey, contextWindow = 2_000_000, costZero = true }) {
  const agentDir = path.join(homeDir, '.omp', 'agent');
  fs.mkdirSync(agentDir, { recursive: true, mode: 0o700 });
  const costLine = costZero
    ? '        cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0 }'
    : '        cost: { input: 1.0, output: 5.0, cacheRead: 0.1, cacheWrite: 1.25 }';
  fs.writeFileSync(path.join(agentDir, 'models.yml'), [
    'providers:',
    '  demo:',
    `    baseUrl: ${baseUrl}`,
    '    api: openai-completions',
    apiKey ? `    apiKey: ${apiKey}` : '    auth: none',
    '    models:',
    `      - id: ${modelId}`,
    '        name: Demo Model',
    '        reasoning: false',
    '        input: [text]',
    `        contextWindow: ${contextWindow}`,
    '        maxTokens: 131072',
    costLine,
    '',
  ].join('\n'), { mode: 0o600 });
}

function writeGitRepo(cwd, homeDir) {
  fs.mkdirSync(cwd, { recursive: true });
  execFileSync('git', ['init', '-q', '-b', 'main'], { cwd });
  fs.writeFileSync(path.join(cwd, 'README.md'), '# WB spike sandbox\n');
  execFileSync('git', ['add', 'README.md'], { cwd });
  execFileSync('git', [
    '-c', 'user.name=WB Spike', '-c', 'user.email=spike@example.invalid',
    'commit', '-q', '-m', 'init',
  ], {
    cwd,
    env: {
      PATH: process.env.PATH || '/usr/bin:/bin',
      HOME: homeDir,
      GIT_TERMINAL_PROMPT: '0',
      GIT_CONFIG_NOSYSTEM: '1',
      LANG: 'en_US.UTF-8',
    },
  });
}

function buildChildEnv({ homeDir, tmpRoot }) {
  const agentDir = path.join(homeDir, '.omp', 'agent');
  return {
    PATH: process.env.PATH || '/usr/bin:/bin',
    HOME: homeDir,
    TMPDIR: tmpRoot,
    TMP: tmpRoot,
    TEMP: tmpRoot,
    LANG: 'en_US.UTF-8',
    LC_ALL: 'en_US.UTF-8',
    NO_COLOR: '1',
    TERM: 'dumb',
    CI: '1',
    GIT_TERMINAL_PROMPT: '0',
    GIT_PAGER: 'cat',
    GIT_CONFIG_NOSYSTEM: '1',
    GIT_CONFIG_GLOBAL: path.join(tmpRoot, 'gitconfig'),
    PI_CODING_AGENT_DIR: agentDir,
    OMP_AGENT_DIR: agentDir,
  };
}

// ---------------------------------------------------------------------------
// Live session runner
// ---------------------------------------------------------------------------

const activePgids = new Set();
let cleanupHooksInstalled = false;

function installGlobalCleanupHooks() {
  if (cleanupHooksInstalled) return;
  cleanupHooksInstalled = true;
  const killAll = () => {
    for (const pgid of activePgids) {
      try { process.kill(-pgid, 'SIGKILL'); } catch {}
    }
  };
  process.on('exit', killAll);
  for (const sig of ['SIGINT', 'SIGTERM']) {
    process.on(sig, () => {
      killAll();
      process.exit(130);
    });
  }
}

async function runScenarioProcess({
  scenarioId,
  ompRealPath,
  mode = 'rpc',
  extraArgs = [],
  overlayYml,
  extensionSource,
  timeoutMs = 45_000,
  endpoint,
  modelSelector,
  runSteps,
}) {
  installGlobalCleanupHooks();
  const tmpRoot = fs.mkdtempSync(path.join(os.tmpdir(), `wb-omp-spike-${scenarioId}-`));
  const realTmpRoot = fs.realpathSync(tmpRoot);
  const homeDir = path.join(realTmpRoot, 'home');
  const cwd = path.join(realTmpRoot, 'repo');
  const sessionDir = path.join(realTmpRoot, 'sessions');
  fs.mkdirSync(path.join(homeDir, '.omp', 'agent'), { recursive: true, mode: 0o700 });
  fs.mkdirSync(sessionDir, { recursive: true, mode: 0o700 });
  writeGitRepo(cwd, homeDir);
  writeModelsYml(homeDir, endpoint);

  let overlayPath = null;
  if (overlayYml) {
    overlayPath = path.join(realTmpRoot, 'overlay.yml');
    fs.writeFileSync(overlayPath, overlayYml, { mode: 0o600 });
  }
  if (extensionSource) {
    const extDir = path.join(homeDir, '.omp', 'agent', 'extensions');
    fs.mkdirSync(extDir, { recursive: true, mode: 0o700 });
    fs.writeFileSync(path.join(extDir, 'wb-ask-probe.ts'), extensionSource, { mode: 0o600 });
  }

  const args = buildOmpArgs({ mode, sessionDir, modelSelector, overlayPath, extraArgs });
  const startTime = Date.now();
  const recorded = [];
  let seq = 0;
  let recordingOpen = true;
  const stderrLines = [];
  const rawInFrames = [];

  const child = spawn(ompRealPath, args, {
    cwd,
    env: buildChildEnv({ homeDir, tmpRoot: realTmpRoot }),
    stdio: ['pipe', 'pipe', 'pipe'],
    detached: true,
  });
  activePgids.add(child.pid);

  let exited = false;
  let exitCode = null;
  let exitSignal = null;
  const exitPromise = new Promise((resolve) => {
    child.once('exit', (code, signal) => {
      exited = true;
      exitCode = code;
      exitSignal = signal;
      resolve({ code, signal });
    });
  });

  const stdoutDecoder = new StringDecoder('utf8');
  let lineBuf = '';
  const lineHandlers = new Set();

  const handleLine = (line) => {
    if (!line.trim()) return;
    let frame;
    try {
      frame = JSON.parse(line);
    } catch {
      stderrLines.push(`[non-json stdout line elided: ${line.length} bytes]`);
      return;
    }
    rawInFrames.push({ t: Date.now() - startTime, frame });
    if (recordingOpen) {
      seq++;
      recorded.push({ seq, t: Date.now() - startTime, dir: 'in', frame });
    }
    for (const h of [...lineHandlers]) h(frame, line);
  };

  child.stdout.on('data', (d) => {
    lineBuf += stdoutDecoder.write(d);
    let idx;
    while ((idx = lineBuf.indexOf('\n')) >= 0) {
      const line = lineBuf.slice(0, idx);
      lineBuf = lineBuf.slice(idx + 1);
      handleLine(line);
    }
  });
  child.stderr.on('data', (d) => {
    const s = d.toString('utf8');
    for (const part of s.split('\n')) {
      if (part.trim()) stderrLines.push(part.slice(0, 500));
    }
    if (stderrLines.length > 80) stderrLines.splice(0, stderrLines.length - 80);
  });

  let scenarioError = null;
  let statsData = null;
  let costUsd = 0;

  try {
    const stepsPromise = runSteps({
      send(obj) {
        const line = JSON.stringify(obj);
        if (recordingOpen) {
          seq++;
          recorded.push({ seq, t: Date.now() - startTime, dir: 'out', frame: obj });
        }
        if (!child.stdin.writable) throw new Error(`stdin closed before sending ${obj.type} (exitCode=${exitCode})`);
        child.stdin.write(line + '\n');
      },
      getInFrames() {
        return rawInFrames.map((x) => x.frame);
      },
      scenarioTimeoutMs: timeoutMs,
      async fetchSessionStats(id) {
        recordingOpen = false;
        const p = new Promise((resolve, reject) => {
          const timer = setTimeout(() => {
            lineHandlers.delete(onFrame);
            reject(new Error(`timeout waiting get_session_stats response ${id}`));
          }, 10_000);
          const onFrame = (f) => {
            if (f.type === 'response' && f.id === id) {
              clearTimeout(timer);
              lineHandlers.delete(onFrame);
              resolve(f);
            }
          };
          lineHandlers.add(onFrame);
        });
        child.stdin.write(JSON.stringify({ type: 'get_session_stats', id }) + '\n');
        const resp = await p;
        statsData = resp.data ?? null;
      },
    });
    let overallTimer = null;
    const overallTimeout = new Promise((_, reject) => {
      overallTimer = setTimeout(() => reject(new Error(`scenario ${scenarioId} exceeded overall timeout ${timeoutMs}ms`)), timeoutMs);
    });
    try {
      await Promise.race([stepsPromise, overallTimeout]);
    } finally {
      clearTimeout(overallTimer);
    }
  } catch (e) {
    scenarioError = e;
  } finally {
    recordingOpen = false;
  }

  // Graceful close: end stdin, wait for exit, then SIGTERM -> SIGKILL ONLY this child process group.
  if (!exited) {
    try { child.stdin.end(); } catch {}
    await Promise.race([exitPromise, new Promise((r) => setTimeout(r, 3000))]);
  }
  if (!exited) {
    try { process.kill(-child.pid, 'SIGTERM'); } catch {}
    await Promise.race([exitPromise, new Promise((r) => setTimeout(r, 1500))]);
  }
  if (!exited) {
    try { process.kill(-child.pid, 'SIGKILL'); } catch {}
    await Promise.race([exitPromise, new Promise((r) => setTimeout(r, 3000))]);
  }
  activePgids.delete(child.pid);

  const durationMs = Date.now() - startTime;
  // If session stats were fetched before an error was thrown, read cost from them; else try a last quick stats read is skipped.
  costUsd = extractCostUsd(statsData);

  try {
    fs.rmSync(tmpRoot, { recursive: true, force: true });
  } catch {}

  if (scenarioError) throw scenarioError;

  return {
    entries: recorded,
    durationMs,
    exitCode,
    exitSignal,
    stderrTail: stderrLines.slice(-20),
    stats: statsData,
    costUsd,
    sanitizePairs: [[realTmpRoot, '<TMP>'], [tmpRoot, '<TMP>'], [os.homedir(), '<HOME>']],
  };
}

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

function makeHelpers(ctx) {
  const { send, getInFrames } = ctx;
  const h = {
    mark() {
      return getInFrames().length;
    },
    async waitFor(pred, timeoutMs, label) {
      return h.waitForNew(0, pred, timeoutMs, label);
    },
    async waitForNew(fromIndex, pred, timeoutMs, label) {
      const start = Date.now();
      for (;;) {
        const hit = getInFrames().slice(fromIndex).find((f) => pred(f));
        if (hit) return hit;
        if (Date.now() - start > timeoutMs) {
          const types = getInFrames().slice(fromIndex).slice(-30).map((f) => f.type + (f.method ? ':' + f.method : '')).join(',');
          throw new Error(`Timed out waiting for ${label} after ${timeoutMs}ms; recent frame types: ${types}`);
        }
        await sleep(25);
      }
    },
    send,
    async handshake() {
      await h.waitFor((f) => f.type === 'ready', 20_000, 'ready frame');
      send({ type: 'negotiate_protocol', id: 'wb_neg_1', protocolVersion: 2 });
      const neg = await h.waitFor((f) => f.type === 'response' && f.id === 'wb_neg_1', 10_000, 'negotiate_protocol response');
      if (!neg.success || neg.data?.protocolVersion !== 2) {
        throw new Error(`negotiate_protocol v2 failed: ${JSON.stringify(neg)}`);
      }
      return neg;
    },
  };
  return h;
}

const HOST_TOOL_DEF = {
  name: 'host_probe_echo',
  label: 'Host Probe Echo',
  description: 'Echo text through the external host for RPC bridge verification.',
  loadMode: 'essential',
  parameters: {
    type: 'object',
    properties: { text: { type: 'string' } },
    required: ['text'],
    additionalProperties: false,
  },
};

const ASK_EXTENSION_SOURCE = `export default function (pi) {
  pi.registerCommand("wb-ask-probe", {
    description: "Probe extension ui.askDialog over RPC",
    async handler(args, ctx) {
      const r = await ctx.ui.askDialog([
        {
          id: "q1",
          question: "Pick flavor?",
          header: "Flavor",
          options: [
            { label: "Vanilla", description: "plain" },
            { label: "Chocolate" }
          ],
          multi: false
        }
      ], { timeout: 30000 });
      ctx.ui.notify("askDialog result: " + JSON.stringify(r), "info");
      return { type: "text", text: "askDialog completed" };
    }
  });
}
`;

function makeScenarioPlan(liveModel) {
  return [
    {
      meta: SCENARIOS[0],
      opts: {},
      async steps(ctx, h) {
        await h.handshake();
      },
    },
    {
      meta: SCENARIOS[1],
      opts: {},
      replies: () => [{ kind: 'text', text: 'Hello from omp RPC; this is a deterministic local mock reply.' }],
      async steps(ctx, h) {
        await h.handshake();
        const from = h.mark();
        ctx.send({ type: 'prompt', id: 'p_text_1', message: liveModel ? 'Reply with the single word: hello' : 'Say hello to the host.' });
        const pr = await h.waitForNew(from, (f) => f.type === 'prompt_result' && f.id === 'p_text_1', 40_000, 'prompt_result for p_text_1');
        if (pr.sessionSettled === true) {
          await h.waitForNew(from, (f) => f.type === 'session_settled', 5_000, 'session_settled after prompt_result');
        }
        await sleep(150);
      },
    },
    {
      meta: SCENARIOS[2],
      opts: { timeoutMs: 45_000 },
      replies: () => [
        { kind: 'tool', name: 'bash', args: { command: 'sleep 2.4 && echo bgdone', timeout: 3 } },
        { kind: 'text', text: 'Background job started; waiting for its completion notice.' },
        { kind: 'text', text: 'Background completion received with bgdone.' },
      ],
      async steps(ctx, h) {
        await h.handshake();
        const from = h.mark();
        ctx.send({
          type: 'prompt',
          id: 'p_bg_1',
          message: liveModel
            ? 'Run `sleep 2.4 && echo bgdone` with bash timeout=3 so it backgrounds, then briefly acknowledge and finish your turn without polling.'
            : 'Start the background sleep task now.',
        });
        await h.waitForNew(from, (f) => f.type === 'prompt_result' && f.id === 'p_bg_1' && f.sessionSettled === false, 25_000, 'prompt_result(sessionSettled=false)');
        await h.waitForNew(from, (f) => f.type === 'session_settled', 30_000, 'session_settled after background drain');
        await sleep(150);
      },
    },
    {
      meta: SCENARIOS[3],
      opts: {},
      replies: () => [
        { kind: 'tool', name: 'host_probe_echo', args: { text: 'ping-123' } },
        { kind: 'text', text: 'Host tool returned ok.' },
        { kind: 'tool', name: 'host_probe_echo', args: { text: 'slow-call' } },
      ],
      async steps(ctx, h) {
        await h.handshake();
        ctx.send({ type: 'set_host_tools', id: 'sht_1', tools: [HOST_TOOL_DEF] });
        await h.waitFor((f) => f.type === 'response' && f.id === 'sht_1' && f.success, 10_000, 'set_host_tools response');

        let from = h.mark();
        ctx.send({ type: 'prompt', id: 'p_ht_1', message: liveModel ? 'Call tool host_probe_echo with text "ping-123".' : 'Call the host probe tool.' });
        const call1 = await h.waitForNew(from, (f) => f.type === 'host_tool_call' && f.toolName === 'host_probe_echo', 25_000, 'host_tool_call #1');
        ctx.send({ type: 'host_tool_update', id: call1.id, partialResult: { content: [{ type: 'text', text: 'partial: processing ping-123' }] } });
        await sleep(80);
        ctx.send({
          type: 'host_tool_result',
          id: call1.id,
          result: { content: [{ type: 'text', text: `pong:${call1.arguments?.text ?? ''}` }], details: { echoedBy: 'wb-spike' } },
        });
        await h.waitForNew(from, (f) => f.type === 'prompt_result' && f.id === 'p_ht_1', 25_000, 'prompt_result for host tool turn');
        await h.waitForNew(from, (f) => f.type === 'session_settled', 10_000, 'session_settled after host tool turn');
        await sleep(100);

        from = h.mark();
        ctx.send({ type: 'prompt', id: 'p_ht_2', message: liveModel ? 'Call tool host_probe_echo with text "slow-call".' : 'Call host probe tool again slowly.' });
        const call2 = await h.waitForNew(from, (f) => f.type === 'host_tool_call' && f.toolName === 'host_probe_echo', 25_000, 'host_tool_call #2');
        ctx.send({ type: 'abort', id: 'abort_ht_1' });
        await h.waitForNew(from, (f) => f.type === 'host_tool_cancel' && f.targetId === call2.id, 10_000, 'host_tool_cancel targeting second call');
        await h.waitForNew(from, (f) => f.type === 'prompt_result' && f.id === 'p_ht_2', 15_000, 'prompt_result for aborted prompt');
        await h.waitForNew(from, (f) => f.type === 'session_settled', 10_000, 'session_settled after abort');
        await sleep(100);
      },
    },
    {
      meta: SCENARIOS[4],
      opts: {},
      replies: () => [
        { kind: 'tool', name: 'read', args: { path: 'wb://probe/doc' } },
        { kind: 'text', text: 'Read uri content successfully.' },
      ],
      async steps(ctx, h) {
        await h.handshake();
        ctx.send({
          type: 'set_host_uri_schemes',
          id: 'suri_1',
          schemes: [{ scheme: 'wb', description: 'Workbench host context scheme', writable: false, immutable: true }],
        });
        await h.waitFor((f) => f.type === 'response' && f.id === 'suri_1' && f.success, 10_000, 'set_host_uri_schemes response');
        const from = h.mark();
        ctx.send({ type: 'prompt', id: 'p_uri_1', message: liveModel ? 'Use read tool to read path wb://probe/doc and summarize it.' : 'Read wb://probe/doc using read.' });
        const hur = await h.waitForNew(from, (f) => f.type === 'host_uri_request' && f.operation === 'read', 25_000, 'host_uri_request read');
        ctx.send({ type: 'host_uri_result', id: hur.id, content: '# WB Probe Doc\nContext supplied by workbench host URI bridge.', contentType: 'text/markdown' });
        await h.waitForNew(from, (f) => f.type === 'prompt_result' && f.id === 'p_uri_1', 25_000, 'prompt_result for uri turn');
        await h.waitForNew(from, (f) => f.type === 'session_settled', 10_000, 'session_settled after uri');
        await sleep(100);
      },
    },
    {
      meta: SCENARIOS[5],
      opts: {
        mode: 'rpc-ui',
        extraArgs: ['--tools', 'read,bash,edit,write,glob,grep,ask'],
        extensionSource: ASK_EXTENSION_SOURCE,
        timeoutMs: 45_000,
      },
      replies: () => [
        {
          kind: 'tool',
          name: 'ask',
          args: {
            questions: [{
              id: 'q1',
              question: 'Pick one from built-in ask?',
              header: 'Choice',
              options: [{ label: 'A', description: 'first option' }, { label: 'B', description: 'second option' }],
              multi: false,
            }],
          },
        },
        { kind: 'text', text: 'Ask tool answered with selected option.' },
      ],
      async steps(ctx, h) {
        await h.handshake();
        ctx.send({ type: 'set_ask_dialog', id: 'sad_1', enabled: true });
        await h.waitFor((f) => f.type === 'response' && f.id === 'sad_1' && f.success && f.data?.enabled === true, 10_000, 'set_ask_dialog response');

        // Part A: extension ui.askDialog -> method='ask' -> AnswersUiResponse
        let from = h.mark();
        ctx.send({ type: 'prompt', id: 'p_ask_ext', message: '/wb-ask-probe' });
        const askUi = await h.waitForNew(from, (f) => f.type === 'extension_ui_request' && f.method === 'ask', 20_000, 'extension_ui_request method=ask');
        ctx.send({
          type: 'extension_ui_response',
          id: askUi.id,
          answers: [{ id: 'q1', selectedOptions: ['Chocolate'] }],
        });
        // Slash command with agentInvoked=false emits prompt_result(sessionSettled=true) and NO session_settled frame.
        await h.waitForNew(from, (f) => f.type === 'prompt_result' && f.id === 'p_ask_ext' && f.sessionSettled === true, 15_000, 'prompt_result for extension ask command');
        await sleep(300);

        // Part B: built-in ask tool -> method='form' (html) -> DataUiResponse
        from = h.mark();
        ctx.send({ type: 'prompt', id: 'p_ask_tool', message: liveModel ? 'Use the ask tool to ask me which option I prefer (A or B).' : 'Use ask tool to ask a question.' });
        const formUi = await h.waitForNew(from, (f) => f.type === 'extension_ui_request' && f.method === 'form' && !f.approval, 25_000, 'extension_ui_request method=form for ask tool');
        const nameMatch = /<input[^>]*\bname="([^"]+)"/.exec(formUi.html || '');
        const fieldName = nameMatch ? nameMatch[1] : 'q1';
        const escapedField = fieldName.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
        const valMatch = new RegExp(`<input[^>]*name="${escapedField}"[^>]*value="([^"]+)"`).exec(formUi.html || '');
        const fieldVal = valMatch ? valMatch[1] : 'A';
        ctx.send({ type: 'extension_ui_response', id: formUi.id, data: { [fieldName]: fieldVal } });
        await h.waitForNew(from, (f) => f.type === 'prompt_result' && f.id === 'p_ask_tool', 25_000, 'prompt_result for ask tool turn');
        await h.waitForNew(from, (f) => f.type === 'session_settled', 10_000, 'session_settled after ask tool');
        await sleep(100);
      },
    },
    {
      meta: SCENARIOS[6],
      opts: {
        overlayYml: 'tools:\n  approvalMode: always-ask\n',
      },
      replies: () => [
        { kind: 'tool', name: 'bash', args: { command: 'echo hello-approval' } },
        { kind: 'text', text: 'Approved bash command completed.' },
        { kind: 'tool', name: 'bash', args: { command: 'echo should-not-run' } },
        { kind: 'text', text: 'Understood, the command was denied.' },
      ],
      async steps(ctx, h) {
        await h.handshake();
        // Turn 1: Approve
        let from = h.mark();
        ctx.send({ type: 'prompt', id: 'p_ap_1', message: liveModel ? 'Run bash command: echo hello-approval' : 'Run echo hello-approval with bash.' });
        const ap1 = await h.waitForNew(from, (f) => f.type === 'extension_ui_request' && f.method === 'select' && f.approval === true, 25_000, 'approval select #1');
        const approveVal = ap1.options.find((o) => o === 'Approve') ?? ap1.options[0];
        ctx.send({ type: 'extension_ui_response', id: ap1.id, value: approveVal });
        await h.waitForNew(from, (f) => f.type === 'prompt_result' && f.id === 'p_ap_1', 25_000, 'prompt_result for approved bash');
        await h.waitForNew(from, (f) => f.type === 'session_settled', 10_000, 'session_settled after approved bash');
        await sleep(100);

        // Turn 2: Deny
        from = h.mark();
        ctx.send({ type: 'prompt', id: 'p_ap_2', message: liveModel ? 'Run bash command: echo should-not-run' : 'Run echo should-not-run with bash.' });
        const ap2 = await h.waitForNew(from, (f) => f.type === 'extension_ui_request' && f.method === 'select' && f.approval === true, 25_000, 'approval select #2');
        const denyVal = ap2.options.find((o) => o === 'Deny') ?? ap2.options[ap2.options.length - 1];
        ctx.send({ type: 'extension_ui_response', id: ap2.id, value: denyVal });
        await h.waitForNew(from, (f) => f.type === 'prompt_result' && f.id === 'p_ap_2', 25_000, 'prompt_result for denied bash');
        await h.waitForNew(from, (f) => f.type === 'session_settled', 10_000, 'session_settled after denied bash');
        await sleep(100);
      },
    },
    {
      meta: SCENARIOS[7],
      opts: { timeoutMs: 60_000 },
      replies: () => {
        const words = Array.from({ length: 512 }, (_, i) => `w${i}alpha${(i * 37) % 97}beta`);
        const parts = [];
        let total = 0;
        for (let i = 0; total < 1_060_000; i++) {
          const s = words[(i * 7 + ((i / 512) | 0)) % words.length] + `-${i.toString(36)} `;
          parts.push(s);
          total += s.length;
        }
        const bigText = parts.join('');
        return [{ kind: 'text', text: bigText, opts: { slice: bigText.length + 10 } }];
      },
      async steps(ctx, h) {
        await h.handshake();
        ctx.send({ type: 'set_event_filter', id: 'sef_1', events: ['message_end'], messageUpdates: 'delta' });
        await h.waitFor((f) => f.type === 'response' && f.id === 'sef_1' && f.success, 10_000, 'set_event_filter response');
        const from = h.mark();
        ctx.send({
          type: 'prompt',
          id: 'p_big_1',
          message: liveModel
            ? 'Output a single continuous text block of at least 1.1 MB consisting of varied indexed words like w0001alpha w0002beta ... (no repetition of identical sentences). Do not call tools.'
            : 'Produce the large deterministic text payload now.',
        });
        await h.waitForNew(from, (f) => f.type === 'prompt_result' && f.id === 'p_big_1', 50_000, 'prompt_result for big output');
        await h.waitForNew(from, (f) => f.type === 'session_settled', 15_000, 'session_settled for big output');
        await sleep(150);
      },
    },
  ];
}

// ---------------------------------------------------------------------------
// Offline fixture validation
// ---------------------------------------------------------------------------

function isObj(v) {
  return v !== null && typeof v === 'object' && !Array.isArray(v);
}

export function checkChunkSequenceIntegrity(frames) {
  const groups = new Map();
  let active = null;
  for (const f of frames) {
    if (!isObj(f)) throw new Error('rpc_chunk check: frame is not an object');
    if (f.type !== 'rpc_chunk') {
      if (active) throw new Error(`rpc_chunk check: non-chunk frame ${f.type} interrupted chunk sequence ${active.chunkId}`);
      continue;
    }
    const { chunkId, index, count, byteLength, data } = f;
    if (typeof chunkId !== 'string' || chunkId.length === 0 || chunkId.length > 128) throw new Error('invalid rpc_chunk chunkId');
    if (!Number.isSafeInteger(index) || !Number.isSafeInteger(count) || !Number.isSafeInteger(byteLength)) {
      throw new Error('rpc_chunk index/count/byteLength must be safe integers');
    }
    if (count < 2 || count > Math.ceil(MAX_REASSEMBLED_BYTES / CHUNK_BYTES) || index < 0 || index >= count) {
      throw new Error(`invalid rpc_chunk count=${count} index=${index}`);
    }
    if (byteLength < MAX_FRAME_BYTES || byteLength > MAX_REASSEMBLED_BYTES) {
      throw new Error(`rpc_chunk byteLength ${byteLength} outside [${MAX_FRAME_BYTES}, ${MAX_REASSEMBLED_BYTES}]`);
    }
    if (typeof data !== 'string' || data.length === 0 || !/^(?:[A-Za-z0-9+/]{4})*(?:[A-Za-z0-9+/]{2}==|[A-Za-z0-9+/]{3}=)?$/.test(data)) {
      throw new Error('rpc_chunk data is not canonical base64');
    }
    const buf = Buffer.from(data, 'base64');
    if (buf.toString('base64') !== data) throw new Error('rpc_chunk data base64 roundtrip mismatch');
    if (buf.byteLength > CHUNK_BYTES) throw new Error(`rpc_chunk decoded payload ${buf.byteLength} > ${CHUNK_BYTES}`);

    if (!active) {
      if (index !== 0) throw new Error(`rpc_chunk sequence must start at index 0 (got ${index})`);
      active = { chunkId, count, byteLength, nextIndex: 0, buffers: [], received: 0 };
      groups.set(chunkId, active);
    }
    if (active.chunkId !== chunkId || active.count !== count || active.byteLength !== byteLength || active.nextIndex !== index) {
      throw new Error(`rpc_chunk sequence mismatch at chunkId=${chunkId} index=${index}`);
    }
    active.buffers.push(buf);
    active.received += buf.byteLength;
    active.nextIndex++;
    if (active.received > active.byteLength) throw new Error('rpc_chunk received bytes exceed declared byteLength');
    if (active.nextIndex === active.count) {
      if (active.received !== active.byteLength) throw new Error('rpc_chunk final received bytes != byteLength');
      const text = new TextDecoder('utf-8', { fatal: true }).decode(Buffer.concat(active.buffers));
      active.decoded = JSON.parse(text);
      if (!isObj(active.decoded)) throw new Error('rpc_chunk reassembled JSON is not an object');
      active = null;
    }
  }
  if (active) throw new Error(`unterminated rpc_chunk sequence ${active.chunkId}`);
  return groups;
}

function verifyScenarioFrames(id, inEntries, allEntries) {
  const inFrames = inEntries.map((e) => e.frame);
  const has = (pred) => inFrames.some(pred);
  const types = new Set(inFrames.map((f) => f.type));
  const inIdxOf = (obj) => inFrames.indexOf(obj);

  switch (id) {
    case '01-ready-handshake': {
      const ready = inFrames.find((f) => f.type === 'ready');
      if (!ready) throw new Error('missing ready frame');
      if (typeof ready.maxFrameBytes !== 'number') throw new Error('ready missing maxFrameBytes');
      if (!has((f) => f.type === 'response' && f.command === 'negotiate_protocol' && f.success === true && f.data?.protocolVersion === 2)) {
        throw new Error('missing negotiate_protocol success response with protocolVersion=2');
      }
      if (!allEntries.some((e) => e.dir === 'out' && e.frame.type === 'negotiate_protocol' && e.frame.protocolVersion === 2)) {
        throw new Error('missing outbound negotiate_protocol request');
      }
      return {};
    }
    case '02-prompt-settled': {
      for (const t of ['response', 'agent_start', 'turn_start', 'message_start', 'message_update', 'message_end', 'turn_end', 'agent_end', 'prompt_result', 'session_settled']) {
        if (!types.has(t)) throw new Error(`missing frame type ${t}`);
      }
      const prIdx = inFrames.findIndex((f) => f.type === 'prompt_result');
      const pr = inFrames[prIdx];
      if (!pr || pr.status !== 'completed' || pr.sessionSettled !== true) throw new Error('prompt_result must have status=completed sessionSettled=true');
      const ssIdx = inFrames.findIndex((f, i) => i > prIdx && f.type === 'session_settled');
      if (ssIdx < 0) throw new Error('session_settled must appear after prompt_result');
      return { promptResultToSettledMs: inEntries[ssIdx].t - inEntries[prIdx].t };
    }
    case '03-background-wake': {
      const prIdx = inFrames.findIndex((f) => f.type === 'prompt_result' && f.sessionSettled === false);
      if (prIdx < 0) throw new Error('missing prompt_result with sessionSettled=false');
      const ssIdx = inFrames.findIndex((f, i) => i > prIdx && f.type === 'session_settled');
      if (ssIdx < 0) throw new Error('missing session_settled after prompt_result(sessionSettled=false)');
      if (!has((f) => f.type === 'agent_end' && f.awaitingAsyncWork === true)) throw new Error('missing agent_end awaitingAsyncWork=true');
      if (!inFrames.some((f, i) => i > prIdx && f.type === 'message_end' && f.message?.role === 'custom' && JSON.stringify(f.message.content).includes('<system-notice>'))) {
        throw new Error('missing custom <system-notice> background wake message after prompt_result');
      }
      const wakeIdx = inFrames.findIndex((f, i) => i > prIdx && f.type === 'agent_start');
      return {
        unsettledPromptResultToSessionSettledMs: inEntries[ssIdx].t - inEntries[prIdx].t,
        unsettledPromptResultToWakeAgentStartMs: wakeIdx >= 0 ? inEntries[wakeIdx].t - inEntries[prIdx].t : null,
      };
    }
    case '04-host-tools': {
      const calls = inFrames.filter((f) => f.type === 'host_tool_call');
      if (calls.length < 2) throw new Error('expected at least 2 host_tool_call frames');
      for (const c of calls) {
        if (typeof c.id !== 'string' || typeof c.toolCallId !== 'string' || !isObj(c.arguments)) throw new Error('host_tool_call missing id/toolCallId/arguments');
      }
      if (!allEntries.some((e) => e.dir === 'out' && e.frame.type === 'host_tool_update' && e.frame.id === calls[0].id && e.frame.partialResult?.content)) {
        throw new Error('missing outbound host_tool_update with partialResult.content');
      }
      if (!allEntries.some((e) => e.dir === 'out' && e.frame.type === 'host_tool_result' && e.frame.id === calls[0].id && Array.isArray(e.frame.result?.content))) {
        throw new Error('missing outbound host_tool_result matching host_tool_call.id');
      }
      if (!has((f) => f.type === 'host_tool_cancel' && f.targetId === calls[1].id)) {
        throw new Error('missing host_tool_cancel with targetId === second host_tool_call.id');
      }
      if (!has((f) => f.type === 'prompt_result' && f.status === 'aborted')) throw new Error('missing prompt_result status=aborted');
      return { hostToolCallCount: calls.length };
    }
    case '05-host-uri': {
      const hur = inFrames.find((f) => f.type === 'host_uri_request');
      if (!hur || hur.operation !== 'read' || typeof hur.url !== 'string' || !hur.url.startsWith('wb://')) {
        throw new Error('missing host_uri_request operation=read url=wb://...');
      }
      if (!allEntries.some((e) => e.dir === 'out' && e.frame.type === 'host_uri_result' && e.frame.id === hur.id && e.frame.contentType === 'text/markdown' && typeof e.frame.content === 'string')) {
        throw new Error('missing outbound host_uri_result matching host_uri_request.id with contentType');
      }
      return {};
    }
    case '06-ask-dialog': {
      const askReq = inFrames.find((f) => f.type === 'extension_ui_request' && f.method === 'ask');
      const formReq = inFrames.find((f) => f.type === 'extension_ui_request' && f.method === 'form');
      if (!askReq || !Array.isArray(askReq.questions)) throw new Error('missing method=ask extension_ui_request with questions');
      if (!allEntries.some((e) => e.dir === 'out' && e.frame.type === 'extension_ui_response' && e.frame.id === askReq.id && Array.isArray(e.frame.answers))) {
        throw new Error('missing AnswersUiResponse matching ask request id');
      }
      if (!formReq || typeof formReq.html !== 'string' || !formReq.html.includes('<form')) {
        throw new Error('missing method=form extension_ui_request with html <form>');
      }
      if (!allEntries.some((e) => e.dir === 'out' && e.frame.type === 'extension_ui_response' && e.frame.id === formReq.id && isObj(e.frame.data))) {
        throw new Error('missing DataUiResponse matching form request id');
      }
      if (inIdxOf(askReq) < 0) throw new Error('unreachable');
      return { sawMethodAsk: true, sawMethodForm: true };
    }
    case '07-approval-select': {
      const selects = inFrames.filter((f) => f.type === 'extension_ui_request' && f.method === 'select' && f.approval === true);
      if (selects.length < 1) throw new Error('missing approval select extension_ui_request');
      for (const s of selects) {
        if (!Array.isArray(s.options) || s.options.length === 0 || typeof s.toolCallId !== 'string') {
          throw new Error('approval select missing options[] or toolCallId');
        }
        const resp = allEntries.find((e) => e.dir === 'out' && e.frame.type === 'extension_ui_response' && e.frame.id === s.id);
        if (!resp || typeof resp.frame.value !== 'string' || !s.options.includes(resp.frame.value)) {
          throw new Error('approval response must carry value equal to one of options strings');
        }
      }
      if (!has((f) => f.type === 'session_settled')) throw new Error('missing session_settled');
      return { approvalSelectCount: selects.length };
    }
    case '08-large-frame-chunk': {
      const chunkFrames = inFrames.filter((f) => f.type === 'rpc_chunk');
      if (chunkFrames.length < 2) throw new Error('expected rpc_chunk frames for >1MiB output');
      const groups = checkChunkSequenceIntegrity(inFrames);
      let sawMessageEnd = false;
      for (const g of groups.values()) {
        if (g.decoded?.type === 'message_end') sawMessageEnd = true;
      }
      if (!sawMessageEnd) throw new Error('no reassembled rpc_chunk group decoded to message_end');
      if (!types.has('prompt_result')) throw new Error('missing prompt_result in large frame scenario');
      if (!types.has('session_settled')) throw new Error('missing session_settled in large frame scenario');
      return { chunkGroups: groups.size, chunkFrames: chunkFrames.length };
    }
    default:
      throw new Error(`unknown scenario id ${id}`);
  }
}

export function validateFixturesDir(dir) {
  const realHome = os.homedir();
  const errors = [];
  const summary = [];

  const metaPath = path.join(dir, 'meta.json');
  let meta = null;
  if (!fs.existsSync(metaPath)) {
    errors.push('meta.json missing');
  } else {
    const rawMeta = fs.readFileSync(metaPath, 'utf8');
    try {
      assertRedactedText(rawMeta, 'meta.json', realHome);
      meta = JSON.parse(rawMeta);
      if (!isObj(meta)) errors.push('meta.json is not an object');
      else {
        if (meta.formatVersion !== FIXTURE_FORMAT_VERSION) errors.push(`meta.json formatVersion must be ${FIXTURE_FORMAT_VERSION}`);
        if (typeof meta.ompVersion !== 'string' || !meta.ompVersion.startsWith('19.8.15')) errors.push(`meta.json ompVersion unexpected: ${meta.ompVersion}`);
        if (meta.captureMethod !== 'local_mock_openai_server' && meta.captureMethod !== 'live_model') errors.push(`unexpected captureMethod ${meta.captureMethod}`);
        if (meta.captureMethod === 'local_mock_openai_server' && meta.externalPaidModelCalls !== false) {
          errors.push('local mock capture must record externalPaidModelCalls=false');
        }
        if (meta.captureMethod === 'local_mock_openai_server' && typeof meta.totalCostUsd === 'number' && meta.totalCostUsd !== 0) {
          errors.push(`local mock capture cost must be 0 USD, got ${meta.totalCostUsd}`);
        }
        if (!Array.isArray(meta.scenarios)) errors.push('meta.json scenarios must be an array');
      }
    } catch (e) {
      errors.push(`meta.json invalid: ${e.message}`);
    }
  }

  for (const sc of SCENARIOS) {
    const filePath = path.join(dir, sc.file);
    if (!fs.existsSync(filePath)) {
      errors.push(`${sc.file} missing`);
      continue;
    }
    const raw = fs.readFileSync(filePath, 'utf8');
    try {
      assertRedactedText(raw, sc.file, realHome);
    } catch (e) {
      errors.push(e.message);
      continue;
    }
    const lines = raw.split('\n').filter((l) => l.length > 0);
    const entries = [];
    let lineError = null;
    for (let i = 0; i < lines.length; i++) {
      try {
        const e = JSON.parse(lines[i]);
        if (!isObj(e)) throw new Error('entry not an object');
        if (e.seq !== i + 1) throw new Error(`seq expected ${i + 1}, got ${e.seq}`);
        if (e.dir !== 'in' && e.dir !== 'out') throw new Error(`dir must be in|out, got ${e.dir}`);
        if (typeof e.t !== 'number' || e.t < 0) throw new Error('t must be non-negative number');
        if (!isObj(e.frame) || typeof e.frame.type !== 'string') throw new Error('frame must be object with string type');
        entries.push(e);
      } catch (err) {
        lineError = `${sc.file}:${i + 1}: ${err.message}`;
        break;
      }
    }
    if (lineError) {
      errors.push(lineError);
      continue;
    }
    if (entries.length < 3) {
      errors.push(`${sc.file} has too few entries (${entries.length})`);
      continue;
    }
    const inEntries = entries.filter((e) => e.dir === 'in');
    try {
      const extra = verifyScenarioFrames(sc.id, inEntries, entries) || {};
      const metaSc = Array.isArray(meta?.scenarios) ? meta.scenarios.find((s) => s.id === sc.id) : null;
      if (!metaSc) errors.push(`meta.json missing scenario entry ${sc.id}`);
      else if (typeof metaSc.durationMs !== 'number' || metaSc.file !== sc.file) {
        errors.push(`meta.json scenario ${sc.id} missing durationMs or mismatched file`);
      }
      summary.push({ id: sc.id, entries: entries.length, inboundFrames: inEntries.length, ...extra });
    } catch (e) {
      errors.push(`${sc.id}: ${e.message}`);
    }
  }

  return { ok: errors.length === 0, errors, summary };
}

// ---------------------------------------------------------------------------
// Capture orchestration
// ---------------------------------------------------------------------------

function extractCostUsd(stats) {
  if (!isObj(stats)) return 0;
  if (typeof stats.cost === 'number' && Number.isFinite(stats.cost)) return stats.cost;
  const candidates = [
    stats.cost?.total,
    stats.costUsd,
    stats.totalCost,
    stats.usage?.cost?.total,
    stats.tokens?.cost?.total,
  ];
  for (const c of candidates) if (typeof c === 'number' && Number.isFinite(c)) return c;
  return 0;
}

async function executeCapture(opts, captureMethod) {
  const isLive = captureMethod === 'live_model';
  let liveEndpoint = null;
  if (isLive) {
    liveEndpoint = resolveLiveModelConfig(process.env); // throws before spawn if guard fails
  }

  const ompBin = resolveOmpBinary(opts.omp);
  process.stdout.write(`omp binary: ${ompBin.path} -> ${ompBin.realPath} (version ${ompBin.version})\n`);

  const mock = isLive ? null : await startMockModelServer();
  const endpoint = isLive
    ? { baseUrl: liveEndpoint.baseUrl, modelId: liveEndpoint.modelId, apiKey: liveEndpoint.apiKey, contextWindow: 2_000_000, costZero: false }
    : { baseUrl: mock.url, modelId: 'demo', apiKey: '', contextWindow: 2_000_000, costZero: true };
  const modelSelector = isLive ? `demo/${liveEndpoint.modelId}` : 'demo/demo';

  const stagingDir = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-omp-fixtures-staging-'));
  let totalCostUsd = 0;
  const scenarioMetas = [];
  const plan = makeScenarioPlan(isLive);

  try {
    for (const item of plan) {
      process.stdout.write(`[capture] ${item.meta.id}: ${item.meta.title}\n`);
      const mockChatBaseline = mock ? mock.getChatRequestCount() : 0;
      const runResult = await runScenarioProcess({
        scenarioId: item.meta.id,
        ompRealPath: ompBin.realPath,
        mode: item.opts.mode || 'rpc',
        extraArgs: item.opts.extraArgs || [],
        overlayYml: item.opts.overlayYml,
        extensionSource: item.opts.extensionSource,
        timeoutMs: item.opts.timeoutMs || 45_000,
        endpoint,
        modelSelector,
        runSteps: async (ctx) => {
          if (mock) mock.setReplies(item.replies ? item.replies() : []);
          const h = makeHelpers(ctx);
          await item.steps(ctx, h);
          await ctx.fetchSessionStats(`stats_${item.meta.id}`);
        },
      });
      const chatRequestCount = mock ? mock.getChatRequestCount() - mockChatBaseline : null;
      totalCostUsd += runResult.costUsd;
      scenarioMetas.push({
        id: item.meta.id,
        file: item.meta.file,
        title: item.meta.title,
        durationMs: runResult.durationMs,
        exitCode: runResult.exitCode,
        exitSignal: runResult.exitSignal,
        chatRequestCount,
        costUsd: runResult.costUsd,
        stats: runResult.stats,
        stderrTail: runResult.stderrTail,
      });

      const sanitize = buildSanitizer([
        ...runResult.sanitizePairs,
        [path.dirname(ompBin.realPath), '<OMP_BIN_DIR>'],
      ]);
      const outText = runResult.entries.map((e) => JSON.stringify(sanitize(e))).join('\n') + '\n';
      fs.writeFileSync(path.join(stagingDir, item.meta.file), outText, { mode: 0o644 });
      process.stdout.write(`  recorded ${runResult.entries.length} frames in ${runResult.durationMs}ms (chat requests=${chatRequestCount}, cost=$${runResult.costUsd.toFixed(4)})\n`);

      if (totalCostUsd > TOTAL_BUDGET_CAP_USD) {
        throw new Error(`Total spend $${totalCostUsd.toFixed(4)} exceeded hard budget cap $${TOTAL_BUDGET_CAP_USD}; aborting remaining scenarios.`);
      }
    }

    const sanitizeMeta = buildSanitizer([[os.homedir(), '<HOME>']]);
    const meta = sanitizeMeta({
      formatVersion: FIXTURE_FORMAT_VERSION,
      ompVersion: ompBin.version.replace(/^omp\//, ''),
      ompVersionRaw: ompBin.version,
      ompPath: ompBin.path,
      ompRealPath: ompBin.realPath,
      baseArgs: buildOmpArgs({ mode: 'rpc', sessionDir: '<TMP>/sessions', modelSelector: 'demo/demo' }),
      captureMethod,
      capturedAt: new Date().toISOString(),
      externalPaidModelCalls: isLive,
      totalCostUsd: Number(totalCostUsd.toFixed(6)),
      liveModelEnvRequired: LIVE_MODEL_ENV,
      maxCostPerScenarioUsd: Number(MAX_COST_PER_SCENARIO_USD),
      maxTimePerScenario: MAX_TIME_PER_SCENARIO,
      totalBudgetCapUsd: TOTAL_BUDGET_CAP_USD,
      protocol: {
        initialReadyProtocolVersion: 1,
        negotiatedProtocolVersion: 2,
        maxFrameBytes: MAX_FRAME_BYTES,
        maxReassembledFrameBytes: MAX_REASSEMBLED_BYTES,
        chunkBytes: CHUNK_BYTES,
        chunkSequenceTimeoutMs: CHUNK_SEQUENCE_TIMEOUT_MS,
        notes: 'Before negotiate_protocol v2 succeeds, frames >maxFrameBytes are truncated/shrunk (never chunked). After v2, serialized frames >maxFrameBytes are split into rpc_chunk groups of <=256KiB raw bytes per chunk.',
      },
      lineFormat: {
        seq: '1-based contiguous entry index within the scenario file',
        t: 'milliseconds since omp child spawn',
        dir: 'in = omp stdout frame (received by host); out = host -> omp stdin frame (sent by host)',
        frame: 'parsed JSON frame exactly as on the wire (after string placeholder redaction)',
      },
      placeholders: { '<TMP>': 'per-scenario temporary root directory', '<HOME>': 'user home directory (redacted)' },
      scenarios: scenarioMetas,
    });
    const metaText = JSON.stringify(meta, null, 2) + '\n';
    assertRedactedText(metaText, 'meta.json', os.homedir());
    fs.writeFileSync(path.join(stagingDir, 'meta.json'), metaText, { mode: 0o644 });

    const validation = validateFixturesDir(stagingDir);
    if (!validation.ok) {
      throw new Error(`Captured fixtures failed validation:\n${validation.errors.join('\n')}`);
    }

    fs.mkdirSync(opts.outDir, { recursive: true, mode: 0o755 });
    for (const f of fs.readdirSync(stagingDir)) {
      fs.copyFileSync(path.join(stagingDir, f), path.join(opts.outDir, f));
    }
    process.stdout.write(`\nFixtures written to ${opts.outDir} and verified offline (${validation.summary.length}/8 scenarios).\n`);
  } finally {
    if (mock) await mock.close();
    try { fs.rmSync(stagingDir, { recursive: true, force: true }); } catch {}
  }
}

// ---------------------------------------------------------------------------
// Self-test (offline)
// ---------------------------------------------------------------------------

function runSelfTest() {
  const failures = [];
  const assert = (cond, msg) => { if (!cond) failures.push(msg); };

  // 1. --execute without env must refuse non-zero and not spawn omp or hit network.
  const cleanEnv = { ...process.env };
  delete cleanEnv[LIVE_MODEL_ENV];
  const r1 = spawnSync(process.execPath, [SCRIPT_PATH, '--execute'], { env: cleanEnv, encoding: 'utf8', timeout: 15_000 });
  assert(r1.status !== 0, '--execute without WB_RUN_LIVE_MODEL_TESTS=1 must exit non-zero');
  assert((r1.stderr + r1.stdout).includes(LIVE_MODEL_ENV), 'refusal message must mention WB_RUN_LIVE_MODEL_TESTS');

  // 2. Even with WB_RUN_LIVE_MODEL_TESTS=1 but missing endpoint env, refuses before spawning omp.
  const r1b = spawnSync(process.execPath, [SCRIPT_PATH, '--execute'], {
    env: { ...cleanEnv, [LIVE_MODEL_ENV]: '1' },
    encoding: 'utf8',
    timeout: 15_000,
  });
  assert(r1b.status !== 0, '--execute without endpoint env must exit non-zero');

  // 3. default --dry-run exits 0
  const r2 = spawnSync(process.execPath, [SCRIPT_PATH, '--dry-run'], { env: cleanEnv, encoding: 'utf8', timeout: 15_000 });
  assert(r2.status === 0, '--dry-run must exit 0');
  assert(r2.stdout.includes('08-large-frame-chunk'), '--dry-run must list all 8 scenarios');

  // 4. Chunk state machine checks
  const basePayload = Buffer.from(JSON.stringify({ type: 'message_end', pad: 'x'.repeat(MAX_FRAME_BYTES + 100) }), 'utf8');
  const slices = [];
  for (let off = 0; off < basePayload.length; off += CHUNK_BYTES) slices.push(basePayload.subarray(off, off + CHUNK_BYTES));
  const chunkFrames = slices.map((b, idx) => ({ type: 'rpc_chunk', chunkId: 'c1', index: idx, count: slices.length, byteLength: basePayload.length, data: b.toString('base64') }));

  try {
    const groups = checkChunkSequenceIntegrity([{ type: 'agent_start' }, ...chunkFrames, { type: 'session_settled' }]);
    assert(groups.get('c1')?.decoded?.type === 'message_end', 'valid chunk sequence must decode message_end');
  } catch (e) {
    failures.push(`valid chunk sequence unexpectedly failed: ${e.message}`);
  }

  let threwInterleave = false;
  try {
    checkChunkSequenceIntegrity([chunkFrames[0], { type: 'notice' }, ...chunkFrames.slice(1)]);
  } catch { threwInterleave = true; }
  assert(threwInterleave, 'interleaved frame inside rpc_chunk sequence must throw');

  let threwSkip = false;
  try {
    checkChunkSequenceIntegrity([chunkFrames[0], chunkFrames[2], ...chunkFrames.slice(3)]);
  } catch { threwSkip = true; }
  assert(threwSkip, 'skipped chunk index must throw');

  let threwRedact = false;
  try { assertRedactedText('{"text":"/Users/someone/private"}', 'synthetic', '/Users/someone'); } catch { threwRedact = true; }
  assert(threwRedact, 'redaction guard must reject /Users/ path');
  let threwKey = false;
  try { assertRedactedText('{"apiKey":"sk-ABCDEFGHIJKLMNOPQRSTUVWX"}', 'synthetic-key', ''); } catch { threwKey = true; }
  assert(threwKey, 'redaction guard must reject real-shaped API key');

  if (failures.length) {
    process.stderr.write(`Self-test FAILED:\n${failures.map((f) => `  - ${f}`).join('\n')}\n`);
    return 1;
  }
  process.stdout.write('Self-test OK: live-model env guard, dry-run safety, rpc_chunk state machine, redaction guard all pass.\n');
  return 0;
}

// ---------------------------------------------------------------------------
// Main
// ---------------------------------------------------------------------------

async function main() {
  const opts = parseArgs(process.argv.slice(2));
  if (opts.help) {
    printHelp();
    return 0;
  }
  if (opts.mode === 'self-test') return runSelfTest();
  if (opts.mode === 'dry-run') {
    process.stdout.write('M0-OMP-01 omp RPC wire capture plan (DRY RUN — nothing spawned, zero network requests)\n');
    const ompPath = opts.omp || path.join(os.homedir(), 'Library', 'Application Support', 'Tern', 'omp', 'bin', 'omp');
    process.stdout.write(`omp binary candidate: ${ompPath}\n`);
    process.stdout.write(`fixture output dir:   ${opts.outDir}\n`);
    process.stdout.write(`hard flags per child: --max-cost ${MAX_COST_PER_SCENARIO_USD} --max-time ${MAX_TIME_PER_SCENARIO}\n`);
    process.stdout.write(`budget cap:           $${TOTAL_BUDGET_CAP_USD} cumulative USD; --execute requires ${LIVE_MODEL_ENV}=1\n`);
    process.stdout.write(`local mock mode:      --execute-local-mock uses 127.0.0.1 mock OpenAI server + temp HOME (cost $0, no paid API)\n\n`);
    for (const s of SCENARIOS) process.stdout.write(`  ${s.id}  ->  ${s.file}  — ${s.title}\n`);
    return 0;
  }
  if (opts.mode === 'check-fixtures') {
    const v = validateFixturesDir(opts.outDir);
    if (!v.ok) {
      process.stderr.write(`Fixture validation FAILED (${opts.outDir}):\n${v.errors.map((e) => `  - ${e}`).join('\n')}\n`);
      return 1;
    }
    process.stdout.write(`Fixture validation OK (${opts.outDir}):\n`);
    for (const s of v.summary) {
      const extraParts = [];
      if (s.unsettledPromptResultToSessionSettledMs !== undefined) {
        extraParts.push(`bgUnsettled->session_settled=${s.unsettledPromptResultToSessionSettledMs}ms`, `bgUnsettled->wakeAgentStart=${s.unsettledPromptResultToWakeAgentStartMs}ms`);
      }
      if (s.promptResultToSettledMs !== undefined) extraParts.push(`prompt_result->session_settled=${s.promptResultToSettledMs}ms`);
      if (s.chunkGroups !== undefined) extraParts.push(`chunkGroups=${s.chunkGroups}`, `chunkFrames=${s.chunkFrames}`);
      const suffix = extraParts.length ? ` (${extraParts.join(', ')})` : '';
      process.stdout.write(`  ${s.id}: ${s.entries} entries (${s.inboundFrames} from omp)${suffix}\n`);
    }
    return 0;
  }
  if (opts.mode === 'execute-local-mock') {
    await executeCapture(opts, 'local_mock_openai_server');
    return 0;
  }
  if (opts.mode === 'execute') {
    resolveLiveModelConfig(process.env); // guard BEFORE any spawn/network; executeCapture re-validates
    await executeCapture(opts, 'live_model');
    return 0;
  }
  throw new Error(`Unhandled mode ${opts.mode}`);
}

if (process.argv[1] && path.resolve(process.argv[1]) === SCRIPT_PATH) {
  main().then((code) => {
    process.exitCode = code ?? 0;
  }).catch((e) => {
    process.stderr.write(`capture-omp-rpc failed: ${e?.message || e}\n`);
    process.exitCode = e?.exitCode ?? 1;
  });
}
