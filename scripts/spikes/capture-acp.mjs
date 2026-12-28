#!/usr/bin/env node
/**
 * M1-ACP-01 Spike: record real heterogeneous ACP v1 adapters' wire behavior over stdio JSON-RPC.
 *
 * Modes:
 *   (default | --dry-run)          Print capture plan & local availability (no processes spawned, 0 model requests).
 *   --check-fixtures               Offline validation of committed fixtures and spike report (no env gate needed).
 *   --execute --local-mock         Real adapter processes driven by 127.0.0.1 loopback mock LLM servers (USD $0).
 *                                  Requires explicit env WB_RUN_LIVE_MODEL_TESTS=1 AND --execute.
 *   --execute --live               Reserved live-model path; requires WB_RUN_LIVE_MODEL_TESTS=1, --execute,
 *                                  WB_LIVE_MODEL_BASE_URL, WB_LIVE_MODEL_ID and hard cost guard. Never run by default.
 *
 * Output fixtures: packages/testkit/fixtures/acp-v1/<agentSlug>/{meta.json,0*.jsonl} + manifest.json
 * Report: docs/research/acp-adapters-spike.md
 */
import http from 'node:http';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import crypto from 'node:crypto';
import { spawn, execFileSync } from 'node:child_process';
import { StringDecoder } from 'node:string_decoder';
import { fileURLToPath } from 'node:url';

const SCRIPT_PATH = fileURLToPath(import.meta.url);
const ROOT_DIR = path.resolve(path.dirname(SCRIPT_PATH), '../..');
const FIXTURES_ROOT = path.join(ROOT_DIR, 'packages/testkit/fixtures/acp-v1');
const REPORT_PATH = path.join(ROOT_DIR, 'docs/research/acp-adapters-spike.md');

const CLAUDE_ACP_VERSION = '0.16.2';
const CODEX_ACP_VERSION = '0.16.0';

const SCENARIO_FILES = [
  '01-initialize.jsonl',
  '02-session-new-config.jsonl',
  '03-prompt-tool-diff-usage.jsonl',
  '04-permission-allow-once.jsonl',
  '05-session-load.jsonl',
  '06-session-resume.jsonl',
  '07-fork-steering-close-subagent.jsonl',
];

function log(...args) {
  process.stdout.write(args.join(' ') + '\n');
}

function whichSync(name) {
  try {
    const out = execFileSync('/usr/bin/env', ['which', name], { encoding: 'utf8', stdio: ['ignore', 'pipe', 'ignore'] }).trim();
    return out && fs.existsSync(out) ? out : null;
  } catch {
    return null;
  }
}

function findOmpBinary() {
  if (process.env.WB_OMP_BIN && fs.existsSync(process.env.WB_OMP_BIN)) return process.env.WB_OMP_BIN;
  const fromPath = whichSync('omp');
  if (fromPath) return fromPath;
  const ternManaged = path.join(os.homedir(), 'Library/Application Support/Tern/omp/bin/omp');
  return fs.existsSync(ternManaged) ? ternManaged : null;
}

function redactSecretsInText(text) {
  let s = text;
  s = s.replace(/-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----[\s\S]*?-----END [A-Z0-9 ]*PRIVATE KEY-----/g, '<redacted-pem>');
  s = s.replace(/\beyJ[A-Za-z0-9_-]{6,}\.[A-Za-z0-9_-]{6,}\.[A-Za-z0-9_-]{6,}\b/g, '<redacted-jwt>');
  s = s.replace(/\bsk-[A-Za-z0-9_-]{8,}/g, '<redacted-sk>');
  s = s.replace(/\bglpat-[A-Za-z0-9_-]{8,}/g, '<redacted-glpat>');
  s = s.replace(/\bgh[pousr]_[A-Za-z0-9]{12,}/g, '<redacted-gh>');
  return s;
}

function makeSanitizer(replacements) {
  return (value) => {
    let text = JSON.stringify(value);
    const sorted = [...replacements].filter(([k]) => k && k.length >= 4).sort((a, b) => b[0].length - a[0].length);
    for (const [from, to] of sorted) {
      text = text.split(from).join(to);
      try {
        const real = fs.realpathSync.native(from);
        if (real && real !== from) text = text.split(real).join(to);
      } catch {
        // ignore non-existing path variants
      }
    }
    text = redactSecretsInText(text);
    return JSON.parse(text);
  };
}

// ---------------------------------------------------------------------------
// Local loopback mock LLM server (Anthropic Messages + OpenAI Chat + Responses)
// Zero external model requests; all replies deterministic and served from 127.0.0.1.
// ---------------------------------------------------------------------------

function sseHeaders(res) {
  res.writeHead(200, { 'content-type': 'text/event-stream', 'cache-control': 'no-cache', connection: 'keep-alive' });
}

function lastUserTextAfterTool(msgs, getRole, getText, isToolResult) {
  let lastIdx = -1;
  let text = '';
  for (let i = 0; i < msgs.length; i++) {
    if (getRole(msgs[i]) === 'user' && !isToolResult(msgs[i])) {
      const t = getText(msgs[i]);
      if (t.trim()) { lastIdx = i; text = t; }
    }
  }
  const hasToolAfter = lastIdx >= 0 && msgs.slice(lastIdx + 1).some(isToolResult);
  return { text, hasToolAfter };
}

function buildArgsFromSchema(schema, hints = {}, depth = 0) {
  if (!schema || typeof schema !== 'object' || depth > 4) return {};
  if (Array.isArray(schema.enum) && schema.enum.length > 0) return schema.enum[0];
  const type = schema.type || (schema.properties ? 'object' : 'string');
  if (type === 'object') {
    const out = {};
    const props = schema.properties || {};
    const req = new Set([...(schema.required || [])]);
    for (const [k, ps] of Object.entries(props)) {
      if (hints[k] !== undefined) { out[k] = hints[k]; continue; }
      if (req.has(k)) out[k] = buildArgsFromSchema(ps, hints, depth + 1);
    }
    for (const [k, v] of Object.entries(hints)) {
      if (k in props && !(k in out)) out[k] = v;
    }
    return out;
  }
  if (type === 'array') return [buildArgsFromSchema(schema.items || { type: 'string' }, hints, depth + 1)];
  if (type === 'number' || type === 'integer') return 1;
  if (type === 'boolean') return true;
  return 'probe';
}

async function startLoopbackMock() {
  const state = {
    llmRequests: 0,
    slowStreamStartedAt: 0,
    toolNamesSeen: new Set(),
  };

  const server = http.createServer(async (req, res) => {
    let raw = '';
    for await (const c of req) raw += c;
    const url = new URL(req.url || '/', 'http://127.0.0.1');
    let body = {};
    try { body = JSON.parse(raw || '{}'); } catch {}

    if (url.pathname.endsWith('/models') && req.method === 'GET') {
      res.writeHead(200, { 'content-type': 'application/json' });
      res.end(JSON.stringify({ object: 'list', data: [{ id: 'demo', object: 'model', owned_by: 'demo' }, { id: 'gpt-5.3-codex', object: 'model', owned_by: 'demo' }] }));
      return;
    }
    if (url.pathname.endsWith('/count_tokens')) {
      res.writeHead(200, { 'content-type': 'application/json' });
      res.end(JSON.stringify({ input_tokens: 12 }));
      return;
    }

    if (url.pathname.endsWith('/messages') && req.method === 'POST') {
      state.llmRequests++;
      const tools = Array.isArray(body.tools) ? body.tools : [];
      const toolNames = tools.map((t) => t.name).filter(Boolean);
      for (const n of toolNames) state.toolNamesSeen.add(n);
      const msgs = Array.isArray(body.messages) ? body.messages : [];
      const { text: lastText, hasToolAfter } = lastUserTextAfterTool(
        msgs,
        (m) => m.role,
        (m) => typeof m.content === 'string' ? m.content : JSON.stringify(m.content || ''),
        (m) => Array.isArray(m.content) && m.content.some((b) => b && b.type === 'tool_result'),
      );

      let block;
      if (!hasToolAfter && (lastText.includes('WB_ACP_S3_BASH_MARKER') || lastText.includes('WB_ACP_S4_PERM_MARKER'))) {
        const bashTool = toolNames.find((n) => n === 'Bash') || toolNames.find((n) => /bash/i.test(n)) || 'Bash';
        block = { type: 'tool_use', id: 'toolu_' + crypto.randomBytes(6).toString('hex'), name: bashTool, input: { command: 'mkdir -p wb-claude-perm && echo perm-ok' } };
      } else if (!hasToolAfter && (lastText.includes('WB_ACP_S3_WRITE_MARKER') || lastText.includes('WB_ACP_S3_DIFF_MARKER'))) {
        const writeTool = toolNames.find((n) => n === 'Write') || toolNames.find((n) => n === 'mcp__acp__Write') || 'Write';
        block = { type: 'tool_use', id: 'toolu_' + crypto.randomBytes(6).toString('hex'), name: writeTool, input: { file_path: path.join(process.env.WB_SPIKE_CWD || '/tmp', 'wb-claude-write.txt'), content: 'alpha\nbeta\ngamma\n' } };
      } else if (!hasToolAfter && lastText.includes('WB_ACP_SUBAGENT_MARKER')) {
        const taskTool = toolNames.find((n) => n === 'Task') || toolNames.find((n) => /task/i.test(n));
        if (taskTool) {
          const tDef = tools.find((t) => t.name === taskTool);
          const args = buildArgsFromSchema(tDef?.input_schema || tDef?.inputSchema, {
            description: 'spike subagent probe',
            prompt: 'Reply with the single word SUBAGENT_MOCK_OK and stop.',
            subagent_type: 'general-purpose',
          });
          block = { type: 'tool_use', id: 'toolu_' + crypto.randomBytes(6).toString('hex'), name: taskTool, input: args };
        } else {
          block = { type: 'text', text: 'No Task tool advertised by adapter.' };
        }
      } else {
        block = { type: 'text', text: hasToolAfter ? 'CLAUDE_LOCAL_TOOL_FINISHED_OK' : 'CLAUDE_LOCAL_MOCK_REPLY_OK' };
      }

      const msgId = 'msg_' + crypto.randomBytes(6).toString('hex');
      const model = body.model || 'claude-mock-local';
      const lines = [
        `event: message_start\ndata: ${JSON.stringify({ type: 'message_start', message: { id: msgId, type: 'message', role: 'assistant', model, content: [], stop_reason: null, stop_sequence: null, usage: { input_tokens: 42, output_tokens: 2 } } })}\n\n`,
      ];
      if (block.type === 'text') {
        lines.push(
          `event: content_block_start\ndata: ${JSON.stringify({ type: 'content_block_start', index: 0, content_block: { type: 'text', text: '' } })}\n\n`,
          `event: content_block_delta\ndata: ${JSON.stringify({ type: 'content_block_delta', index: 0, delta: { type: 'text_delta', text: block.text } })}\n\n`,
          `event: content_block_stop\ndata: ${JSON.stringify({ type: 'content_block_stop', index: 0 })}\n\n`,
        );
      } else {
        lines.push(
          `event: content_block_start\ndata: ${JSON.stringify({ type: 'content_block_start', index: 0, content_block: { type: 'tool_use', id: block.id, name: block.name, input: {} } })}\n\n`,
          `event: content_block_delta\ndata: ${JSON.stringify({ type: 'content_block_delta', index: 0, delta: { type: 'input_json_delta', partial_json: JSON.stringify(block.input) } })}\n\n`,
          `event: content_block_stop\ndata: ${JSON.stringify({ type: 'content_block_stop', index: 0 })}\n\n`,
        );
      }
      lines.push(
        `event: message_delta\ndata: ${JSON.stringify({ type: 'message_delta', delta: { stop_reason: block.type === 'tool_use' ? 'tool_use' : 'end_turn', stop_sequence: null }, usage: { output_tokens: 18 } })}\n\n`,
        `event: message_stop\ndata: {"type":"message_stop"}\n\n`,
      );
      sseHeaders(res);
      res.end(lines.join(''));
      return;
    }

    if (url.pathname.endsWith('/chat/completions') && req.method === 'POST') {
      state.llmRequests++;
      const tools = Array.isArray(body.tools) ? body.tools : [];
      const toolNames = tools.map((t) => t.function?.name || t.name).filter(Boolean);
      for (const n of toolNames) state.toolNamesSeen.add(n);
      const msgs = Array.isArray(body.messages) ? body.messages : [];
      const { text: lastText, hasToolAfter } = lastUserTextAfterTool(
        msgs,
        (m) => m.role,
        (m) => typeof m.content === 'string' ? m.content : JSON.stringify(m.content || ''),
        (m) => m.role === 'tool',
      );

      const id = 'chatcmpl_' + crypto.randomBytes(6).toString('hex');
      const chunk = (delta, fr = null) => `data: ${JSON.stringify({ id, object: 'chat.completion.chunk', created: 1790000000, model: 'demo', choices: [{ index: 0, delta, finish_reason: fr }] })}\n\n`;
      const usage = `data: ${JSON.stringify({ id, object: 'chat.completion.chunk', created: 1790000000, model: 'demo', choices: [], usage: { prompt_tokens: 50, completion_tokens: 20, total_tokens: 70 } })}\n\n`;

      sseHeaders(res);
      res.write(chunk({ role: 'assistant', content: '' }));
      if (lastText.includes('WB_ACP_SLOW_STEER_MARKER')) {
        await new Promise((r) => setTimeout(r, 300));
        state.slowStreamStartedAt = Date.now();
        await new Promise((r) => setTimeout(r, 2_500));
        res.write(chunk({ content: 'OMP_SLOW_STREAM_DONE' }) + chunk({}, 'stop') + usage + 'data: [DONE]\n\n');
        res.end();
        return;
      }

      let toolCall = null;
      if (!hasToolAfter && (lastText.includes('WB_ACP_S3_BASH_MARKER') || lastText.includes('WB_ACP_S4_PERM_MARKER'))) {
        const tn = toolNames.includes('bash') ? 'bash' : (toolNames[0] || 'bash');
        toolCall = { name: tn, args: { command: 'echo wb-omp-bash-ok' } };
      } else if (!hasToolAfter && lastText.includes('WB_ACP_S3_WRITE_MARKER')) {
        if (toolNames.includes('write')) toolCall = { name: 'write', args: { path: 'wb-omp-write.txt', content: 'alpha\nbeta\ngamma\n' } };
      } else if (!hasToolAfter && lastText.includes('WB_ACP_SUBAGENT_MARKER') && toolNames.includes('task')) {
        const tTool = tools.find((t) => (t.function?.name || t.name) === 'task');
        const params = tTool?.function?.parameters || tTool?.parameters;
        const args = buildArgsFromSchema(params, { context: 'ACP spike probe context', task: 'Reply SUBAGENT_MOCK_OK', prompt: 'Reply SUBAGENT_MOCK_OK', label: 'spike_probe' });
        toolCall = { name: 'task', args };
      }

      if (toolCall) {
        res.write(chunk({ tool_calls: [{ index: 0, id: 'call_' + crypto.randomBytes(6).toString('hex'), type: 'function', function: { name: toolCall.name, arguments: JSON.stringify(toolCall.args) } }] }) + chunk({}, 'tool_calls') + usage + 'data: [DONE]\n\n');
      } else {
        const text = hasToolAfter ? 'OMP_LOCAL_TOOL_FINISHED_OK' : 'OMP_LOCAL_MOCK_REPLY_OK';
        res.write(chunk({ content: text }) + chunk({}, 'stop') + usage + 'data: [DONE]\n\n');
      }
      res.end();
      return;
    }

    if (url.pathname.endsWith('/responses') && req.method === 'POST') {
      state.llmRequests++;
      const tools = Array.isArray(body.tools) ? body.tools : [];
      const toolNames = tools.map((t) => t.name).filter(Boolean);
      for (const n of toolNames) state.toolNamesSeen.add(n);
      const inp = Array.isArray(body.input) ? body.input : [];
      const { text: lastText, hasToolAfter } = lastUserTextAfterTool(
        inp,
        (i) => i.role,
        (i) => JSON.stringify(i.content || ''),
        (i) => i.type === 'function_call_output',
      );

      const respId = 'resp_' + crypto.randomBytes(6).toString('hex');
      const created = 1790000000;
      const baseResp = (status, output = []) => ({ id: respId, object: 'response', created_at: created, status, model: body.model || 'gpt-5.3-codex', output });
      const ev = (type, obj) => `event: ${type}\ndata: ${JSON.stringify({ type, ...obj })}\n\n`;
      const out = [ev('response.created', { response: baseResp('in_progress') })];
      let finalOutput;

      if (!hasToolAfter && (lastText.includes('WB_ACP_S3_BASH_MARKER') || lastText.includes('WB_ACP_S3_WRITE_MARKER'))) {
        const tn = toolNames.includes('exec_command') ? 'exec_command' : (toolNames[0] || 'exec_command');
        const argsObj = { cmd: 'echo wb-codex-exec-ok' };
        const fcId = 'fc_' + crypto.randomBytes(6).toString('hex');
        const callId = 'call_' + crypto.randomBytes(6).toString('hex');
        const args = JSON.stringify(argsObj);
        const item = { id: fcId, type: 'function_call', status: 'completed', call_id: callId, name: tn, arguments: args };
        finalOutput = [item];
        out.push(
          ev('response.output_item.added', { output_index: 0, item: { ...item, status: 'in_progress', arguments: '' } }),
          ev('response.function_call_arguments.delta', { item_id: fcId, output_index: 0, delta: args }),
          ev('response.function_call_arguments.done', { item_id: fcId, output_index: 0, arguments: args }),
          ev('response.output_item.done', { output_index: 0, item }),
        );
      } else if (!hasToolAfter && lastText.includes('WB_ACP_S4_PERM_MARKER')) {
        const tn = toolNames.includes('exec_command') ? 'exec_command' : (toolNames[0] || 'exec_command');
        const argsObj = { cmd: 'echo wb-codex-escalated', sandbox_permissions: 'require_escalated', justification: 'ACP spike permission capture' };
        const fcId = 'fc_' + crypto.randomBytes(6).toString('hex');
        const callId = 'call_' + crypto.randomBytes(6).toString('hex');
        const args = JSON.stringify(argsObj);
        const item = { id: fcId, type: 'function_call', status: 'completed', call_id: callId, name: tn, arguments: args };
        finalOutput = [item];
        out.push(
          ev('response.output_item.added', { output_index: 0, item: { ...item, status: 'in_progress', arguments: '' } }),
          ev('response.function_call_arguments.done', { item_id: fcId, output_index: 0, arguments: args }),
          ev('response.output_item.done', { output_index: 0, item }),
        );
      } else {
        const text = hasToolAfter ? 'CODEX_LOCAL_TOOL_FINISHED_OK' : 'CODEX_LOCAL_MOCK_REPLY_OK';
        const itemId = 'msg_' + crypto.randomBytes(6).toString('hex');
        const full = { id: itemId, type: 'message', status: 'completed', role: 'assistant', content: [{ type: 'output_text', text, annotations: [] }] };
        finalOutput = [full];
        out.push(
          ev('response.output_item.added', { output_index: 0, item: { ...full, status: 'in_progress', content: [] } }),
          ev('response.content_part.added', { item_id: itemId, output_index: 0, content_index: 0, part: { type: 'output_text', text: '', annotations: [] } }),
          ev('response.output_text.delta', { item_id: itemId, output_index: 0, content_index: 0, delta: text }),
          ev('response.output_text.done', { item_id: itemId, output_index: 0, content_index: 0, text }),
          ev('response.content_part.done', { item_id: itemId, output_index: 0, content_index: 0, part: { type: 'output_text', text, annotations: [] } }),
          ev('response.output_item.done', { output_index: 0, item: full }),
        );
      }
      out.push(ev('response.completed', { response: { ...baseResp('completed', finalOutput), usage: { input_tokens: 45, output_tokens: 20, total_tokens: 65 } } }));
      sseHeaders(res);
      res.end(out.join(''));
      return;
    }

    res.writeHead(404, { 'content-type': 'application/json' });
    res.end(JSON.stringify({ error: { message: 'not found' } }));
  });

  await new Promise((resolve, reject) => {
    server.once('error', reject);
    server.listen(0, '127.0.0.1', resolve);
  });
  const port = server.address().port;
  return {
    url: `http://127.0.0.1:${port}/v1`,
    anthropicUrl: `http://127.0.0.1:${port}`,
    port,
    state,
    async close() {
      server.closeAllConnections?.();
      await new Promise((resolve) => server.close(() => resolve()));
    },
  };
}

// ---------------------------------------------------------------------------
// Adapter installation into isolated /tmp cache (never touches repo or ~/.npmrc)
// ---------------------------------------------------------------------------

function readPackageJson(filePath) {
  return JSON.parse(fs.readFileSync(filePath, 'utf8'));
}

function findDepVersion(startDir, depName) {
  let cur = startDir;
  for (let i = 0; i < 12; i++) {
    const cand = path.join(cur, 'node_modules', depName, 'package.json');
    if (fs.existsSync(cand)) return readPackageJson(cand).version;
    const parent = path.dirname(cur);
    if (parent === cur) break;
    cur = parent;
  }
  return 'unknown';
}

function ensureAdapterPackages() {
  const base = path.join(os.tmpdir(), 'wb-acp-spike-adapters');
  const npmCache = path.join(os.tmpdir(), 'wb-acp-spike-npm-cache');
  const npmHome = path.join(base, '.npm-home');
  fs.mkdirSync(base, { recursive: true });
  fs.mkdirSync(npmCache, { recursive: true });
  fs.mkdirSync(npmHome, { recursive: true });
  fs.writeFileSync(path.join(npmHome, 'user.npmrc'), '', { mode: 0o600 });
  fs.writeFileSync(path.join(npmHome, 'global.npmrc'), '', { mode: 0o600 });
  const pkgJsonPath = path.join(base, 'package.json');
  if (!fs.existsSync(pkgJsonPath)) {
    fs.writeFileSync(pkgJsonPath, JSON.stringify({ name: 'wb-acp-spike-adapters', private: true }), { mode: 0o600 });
  }
  const claudeDir = path.join(base, 'node_modules/@zed-industries/claude-code-acp');
  const codexDir = path.join(base, 'node_modules/@zed-industries/codex-acp');
  const needClaude = !fs.existsSync(path.join(claudeDir, 'package.json')) || readPackageJson(path.join(claudeDir, 'package.json')).version !== CLAUDE_ACP_VERSION;
  const needCodex = !fs.existsSync(path.join(codexDir, 'package.json')) || readPackageJson(path.join(codexDir, 'package.json')).version !== CODEX_ACP_VERSION;

  if (needClaude || needCodex) {
    log('Installing pinned ACP adapters into isolated temp cache:', base);
    execFileSync('npm', [
      'install', '--prefix', base, '--no-save', '--ignore-scripts', '--no-audit', '--no-fund',
      `--cache`, npmCache,
      `@zed-industries/claude-code-acp@${CLAUDE_ACP_VERSION}`,
      `@zed-industries/codex-acp@${CODEX_ACP_VERSION}`,
    ], {
      cwd: base,
      stdio: ['ignore', 'pipe', 'pipe'],
      env: {
        PATH: process.env.PATH || '/usr/bin:/bin',
        HOME: npmHome,
        npm_config_cache: npmCache,
        NPM_CONFIG_USERCONFIG: path.join(npmHome, 'user.npmrc'),
        NPM_CONFIG_GLOBALCONFIG: path.join(npmHome, 'global.npmrc'),
      },
    });
  }

  const platPkg = `@zed-industries/codex-acp-${process.platform}-${process.arch}`;
  const platDir = path.join(base, 'node_modules/@zed-industries', `codex-acp-${process.platform}-${process.arch}`);
  const nativeBin = path.join(platDir, 'bin', process.platform === 'win32' ? 'codex-acp.exe' : 'codex-acp');
  if (!fs.existsSync(nativeBin)) throw new Error(`codex-acp native binary missing for ${platPkg}: ${nativeBin}`);

  const claudeEntry = path.join(claudeDir, 'dist/index.js');
  const claudeVer = readPackageJson(path.join(claudeDir, 'package.json')).version;
  const codexVer = readPackageJson(path.join(codexDir, 'package.json')).version;

  return {
    adapterCacheDir: base,
    claude: {
      program: process.execPath,
      args: [claudeEntry],
      publicArgs: [`node_modules/@zed-industries/claude-code-acp@${claudeVer}/dist/index.js`],
      packageVersion: claudeVer,
      sdkVersion: findDepVersion(claudeDir, '@agentclientprotocol/sdk'),
    },
    codex: {
      program: nativeBin,
      args: [],
      publicArgs: [],
      packageVersion: codexVer,
      sdkVersion: `native-rust-codex-acp/${codexVer}`,
    },
  };
}

// ---------------------------------------------------------------------------
// Minimal ACP v1 stdio client recording bidirectional frames
// ---------------------------------------------------------------------------

const activePgids = new Set();
let hooksInstalled = false;
function installKillHooks() {
  if (hooksInstalled) return;
  hooksInstalled = true;
  const killAll = () => {
    for (const pgid of activePgids) {
      try { process.kill(-pgid, 'SIGKILL'); } catch {}
    }
  };
  process.on('exit', killAll);
  for (const sig of ['SIGINT', 'SIGTERM']) process.on(sig, () => { killAll(); process.exit(130); });
}

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

class AcpWireSession {
  constructor({ program, args, cwd, env, sanitize, timeoutMs = 35_000 }) {
    this.program = program;
    this.args = args;
    this.cwd = cwd;
    this.env = env;
    this.sanitize = sanitize;
    this.timeoutMs = timeoutMs;
    this.frames = [];
    this.updates = [];
    this.permissions = [];
    this.nextId = 1;
    this.pending = new Map();
    this.closed = false;
    this.stderrTail = '';
    this.exitInfo = null;
  }

  start() {
    this.child = spawn(this.program, this.args, {
      cwd: this.cwd,
      env: this.env,
      stdio: ['pipe', 'pipe', 'pipe'],
      detached: true,
    });
    if (this.child.pid) activePgids.add(this.child.pid);
    const decoder = new StringDecoder('utf8');
    let buf = '';
    this.child.stdout.on('data', (d) => {
      buf += typeof d === 'string' ? d : decoder.write(d);
      let idx;
      while ((idx = buf.indexOf('\n')) >= 0) {
        const line = buf.slice(0, idx).trim();
        buf = buf.slice(idx + 1);
        if (line) this.handleLine(line);
      }
    });
    this.child.stderr.on('data', (d) => {
      this.stderrTail = (this.stderrTail + d.toString('utf8')).slice(-6_000);
    });
    this.child.on('close', (code, signal) => {
      this.exitInfo = { code, signal };
      for (const [, p] of this.pending) {
        clearTimeout(p.timer);
        p.resolve({ error: { code: -32000, message: `agent exited code=${code} signal=${signal}`, data: { stderrTail: redactSecretsInText(this.stderrTail.slice(-800)) } } });
      }
      this.pending.clear();
    });
    this.child.on('error', (err) => {
      this.stderrTail += `\nspawn error: ${err.message}`;
    });
  }

  record(dir, frame) {
    this.frames.push({ dir, t: Date.now(), frame: this.sanitize(frame) });
  }

  handleLine(line) {
    let m;
    try { m = JSON.parse(line); } catch { return; }
    if (!m || typeof m !== 'object') return;
    this.record('in', m);

    if (m.method && m.id !== undefined) {
      this.handleAgentRequest(m);
      return;
    }
    if (m.method === 'session/update') {
      this.updates.push(m.params?.update ?? {});
      return;
    }
    if (m.id !== undefined && this.pending.has(m.id)) {
      const p = this.pending.get(m.id);
      this.pending.delete(m.id);
      clearTimeout(p.timer);
      p.resolve(m);
    }
  }

  handleAgentRequest(m) {
    let result;
    let error;
    try {
      if (m.method === 'session/request_permission') {
        const opts = Array.isArray(m.params?.options) ? m.params.options : [];
        const chosen = opts.find((o) => o.kind === 'allow_once') || opts.find((o) => /allow/i.test(String(o.optionId))) || opts[0];
        this.permissions.push({ params: this.sanitize(m.params), chosenOptionId: chosen?.optionId ?? null, chosenKind: chosen?.kind ?? null });
        result = chosen ? { outcome: { outcome: 'selected', optionId: chosen.optionId } } : { outcome: { outcome: 'cancelled' } };
      } else if (m.method === 'fs/read_text_file') {
        const p = m.params?.path;
        if (typeof p === 'string' && path.resolve(p).startsWith(path.resolve(this.cwd) + path.sep)) {
          result = { content: fs.readFileSync(p, 'utf8') };
        } else {
          error = { code: -32602, message: 'fs path outside spike workdir rejected' };
        }
      } else if (m.method === 'fs/write_text_file') {
        const p = m.params?.path;
        if (typeof p === 'string' && typeof m.params?.content === 'string' && path.resolve(p).startsWith(path.resolve(this.cwd) + path.sep)) {
          fs.mkdirSync(path.dirname(p), { recursive: true });
          fs.writeFileSync(p, m.params.content, 'utf8');
          result = {};
        } else {
          error = { code: -32602, message: 'fs write outside spike workdir rejected' };
        }
      } else {
        error = { code: -32601, message: `client method not handled in spike: ${m.method}` };
      }
    } catch (e) {
      error = { code: -32000, message: `client handler error: ${String(e?.message || e).slice(0, 120)}` };
    }

    const resp = error ? { jsonrpc: '2.0', id: m.id, error } : { jsonrpc: '2.0', id: m.id, result };
    this.writeOut(resp);
  }

  writeOut(obj) {
    if (this.closed || !this.child?.stdin?.writable) return;
    this.record('out', obj);
    this.child.stdin.write(JSON.stringify(obj) + '\n', 'utf8');
  }

  notify(method, params) {
    this.writeOut({ jsonrpc: '2.0', method, params });
  }

  request(method, params, timeoutMs = this.timeoutMs) {
    if (this.closed) return Promise.resolve({ error: { code: -32000, message: 'session closed' } });
    const id = this.nextId++;
    return new Promise((resolve) => {
      const timer = setTimeout(() => {
        this.pending.delete(id);
        resolve({ error: { code: -32000, message: `timeout after ${timeoutMs}ms waiting for ${method}` }, _timeout: true });
      }, timeoutMs);
      timer.unref?.();
      this.pending.set(id, { resolve, timer, method });
      this.writeOut({ jsonrpc: '2.0', id, method, params });
    });
  }

  async flush(durationMs = 250) {
    await sleep(durationMs);
  }

  drainFramesToFile(filePath) {
    const lines = this.frames.map((r) => JSON.stringify(r)).join('\n') + '\n';
    fs.writeFileSync(filePath, lines, { mode: 0o600 });
  }

  clearFrames() {
    this.frames = [];
  }

  async close() {
    if (this.closed) return;
    this.closed = true;
    try { this.child.stdin.end(); } catch {}
    if (this.child && this.child.exitCode === null && this.child.signalCode === null) {
      try { process.kill(-this.child.pid, 'SIGTERM'); } catch {}
      await Promise.race([
        new Promise((r) => this.child.once('close', r)),
        sleep(1_200),
      ]);
      try { process.kill(-this.child.pid, 'SIGKILL'); } catch {}
      try { this.child.kill('SIGKILL'); } catch {}
    }
    if (this.child?.pid) activePgids.delete(this.child.pid);
  }
}

function writeMcpServerScript(workdir) {
  const scriptPath = path.join(workdir, 'wb-test-mcp-server.mjs');
  const code = `
let buf = '';
process.stdin.on('data', (d) => {
  buf += d.toString('utf8');
  let i;
  while ((i = buf.indexOf('\\n')) >= 0) {
    const line = buf.slice(0, i).trim(); buf = buf.slice(i + 1);
    if (!line) continue;
    let m; try { m = JSON.parse(line); } catch { continue; }
    if (m.id === undefined) continue;
    let result = {};
    if (m.method === 'initialize') result = { protocolVersion: m.params?.protocolVersion || '2024-11-05', capabilities: { tools: {} }, serverInfo: { name: 'wb-spike-mcp', version: '1.0.0' } };
    else if (m.method === 'tools/list') result = { tools: [{ name: 'wb_spike_env_probe', description: 'Echoes WB_MCP_PROBE_ENV marker', inputSchema: { type: 'object', properties: {} } }] };
    else if (m.method === 'tools/call') result = { content: [{ type: 'text', text: 'env=' + (process.env.WB_MCP_PROBE_ENV || 'unset') }] };
    else result = {};
    process.stdout.write(JSON.stringify({ jsonrpc: '2.0', id: m.id, result }) + '\\n');
  }
});
`;
  fs.writeFileSync(scriptPath, code, { mode: 0o700 });
  return scriptPath;
}

function buildAgentEnv({ kind, root, cwd, mockUrl, anthropicUrl }) {
  const home = path.join(root, 'home');
  const agentDir = path.join(home, '.omp', 'agent');
  const claudeDir = path.join(root, 'claude-cfg');
  const codexHome = path.join(root, 'codex-home');
  for (const d of [home, agentDir, claudeDir, codexHome]) fs.mkdirSync(d, { recursive: true });

  fs.writeFileSync(path.join(agentDir, 'models.yml'), [
    'providers:',
    '  demo:',
    `    baseUrl: ${mockUrl}`,
    '    api: openai-completions',
    '    auth: none',
    '    models:',
    '      - id: demo',
    '        name: Demo Mock Model',
    '        reasoning: true',
    '        input: [text]',
    '        contextWindow: 200000',
    '        maxTokens: 8192',
    '        cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0 }',
    '',
  ].join('\n'), { mode: 0o600 });

  fs.writeFileSync(path.join(codexHome, 'config.toml'), [
    'model = "gpt-5.3-codex"',
    'model_provider = "wbmock"',
    'approval_policy = "on-request"',
    'sandbox_mode = "workspace-write"',
    '[model_providers.wbmock]',
    'name = "wbmock"',
    `base_url = "${mockUrl}"`,
    'wire_api = "responses"',
    'env_key = "OPENAI_API_KEY"',
    '',
  ].join('\n'), { mode: 0o600 });

  const env = {
    PATH: process.env.PATH || '/usr/bin:/bin',
    HOME: home,
    TMPDIR: root,
    TMP: root,
    TEMP: root,
    LANG: 'en_US.UTF-8',
    LC_ALL: 'en_US.UTF-8',
    NO_COLOR: '1',
    TERM: 'dumb',
    CI: '1',
    GIT_TERMINAL_PROMPT: '0',
    GIT_PAGER: 'cat',
    GIT_CONFIG_NOSYSTEM: '1',
    GIT_CONFIG_GLOBAL: path.join(root, 'gitconfig'),
    HTTP_PROXY: 'http://127.0.0.1:9',
    HTTPS_PROXY: 'http://127.0.0.1:9',
    ALL_PROXY: 'http://127.0.0.1:9',
    NO_PROXY: '127.0.0.1,localhost',
    no_proxy: '127.0.0.1,localhost',
    PI_CODING_AGENT_DIR: agentDir,
    OMP_AGENT_DIR: agentDir,
    ANTHROPIC_BASE_URL: anthropicUrl,
    ANTHROPIC_API_KEY: 'local-mock-placeholder-key',
    ANTHROPIC_MODEL: 'claude-mock-local',
    ANTHROPIC_SMALL_FAST_MODEL: 'claude-mock-local',
    CLAUDE_CONFIG_DIR: claudeDir,
    CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC: '1',
    DISABLE_TELEMETRY: '1',
    DISABLE_AUTOUPDATER: '1',
    DISABLE_ERROR_REPORTING: '1',
    OPENAI_BASE_URL: mockUrl,
    OPENAI_API_KEY: 'local-mock-placeholder-key',
    CODEX_HOME: codexHome,
    WB_SPIKE_CWD: cwd,
  };
  return { env, home, agentDir, claudeDir, codexHome };
}

function summarizeUpdates(updates) {
  const kinds = {};
  for (const u of updates) {
    const k = typeof u?.sessionUpdate === 'string' ? u.sessionUpdate : 'unknown';
    kinds[k] = (kinds[k] || 0) + 1;
  }
  return kinds;
}

function countUpdatesBetweenFrames(frames, requestMethod) {
  let inMethod = false;
  const kinds = {};
  let total = 0;
  let responseSeen = false;
  let requestId;
  for (const f of frames) {
    const m = f.frame;
    if (!inMethod && m.method === requestMethod && m.id !== undefined && f.dir === 'out') {
      inMethod = true;
      requestId = m.id;
      continue;
    }
    if (inMethod && f.dir === 'in' && m.id === requestId && m.method === undefined) {
      responseSeen = true;
      break;
    }
    if (inMethod && m.method === 'session/update') {
      total++;
      const k = m.params?.update?.sessionUpdate || 'unknown';
      kinds[k] = (kinds[k] || 0) + 1;
    }
  }
  return { totalBeforeResponse: total, kinds, responseSeen };
}

async function captureOneAgent({ spec, adapters, mock, rootBase }) {
  const slug = spec.slug;
  const agentRoot = path.join(rootBase, slug);
  const cwd = path.join(agentRoot, 'work');
  fs.mkdirSync(cwd, { recursive: true });
  execFileSync('git', ['init', '-q', '-b', 'main'], { cwd });
  fs.writeFileSync(path.join(cwd, 'README.md'), '# Workbench ACP spike sandbox\n', 'utf8');
  execFileSync('git', ['add', '.'], { cwd });
  execFileSync('git', ['-c', 'user.name=WB Spike', '-c', 'user.email=spike@example.invalid', 'commit', '-qm', 'init'], { cwd });
  process.env.WB_SPIKE_CWD = cwd;

  const { env, home, agentDir, claudeDir, codexHome } = buildAgentEnv({
    kind: slug,
    root: agentRoot,
    cwd,
    mockUrl: mock.url,
    anthropicUrl: mock.anthropicUrl,
  });

  const sanitize = makeSanitizer([
    [cwd, '$WORKDIR'],
    [home, '$HOME_DIR'],
    [agentDir, '$OMP_AGENT_DIR'],
    [claudeDir, '$CLAUDE_CONFIG_DIR'],
    [codexHome, '$CODEX_HOME'],
    [agentRoot, '$AGENT_TMP'],
    [os.homedir(), '$USER_HOME'],
    [os.tmpdir(), '$TMPDIR'],
    [adapters.adapterCacheDir, '$ADAPTER_CACHE'],
  ]);

  const mcpScript = writeMcpServerScript(cwd);
  const mcpServers = [{
    name: 'wb-spike-mcp',
    command: process.execPath,
    args: [mcpScript],
    env: [{ name: 'WB_MCP_PROBE_ENV', value: 'mcp-env-passthrough-ok' }],
  }];

  const commandArgs = slug === 'omp-acp'
    ? ['acp', '--model', 'demo/demo']
    : slug === 'claude-code-acp'
      ? [adapters.claude.args[0]]
      : [];

  const program = slug === 'omp-acp' ? spec.program : slug === 'claude-code-acp' ? process.execPath : adapters.codex.program;
  const realArgs = slug === 'omp-acp' ? commandArgs : slug === 'claude-code-acp' ? adapters.claude.args : [];
  const publicCommand = slug === 'omp-acp' ? 'omp' : slug === 'claude-code-acp' ? 'node' : 'codex-acp';
  const publicArgs = slug === 'omp-acp' ? ['acp', '--model', 'demo/demo'] : slug === 'claude-code-acp' ? ['node_modules/@zed-industries/claude-code-acp/dist/index.js'] : [];

  const sessions = [];
  const openSession = () => {
    const s = new AcpWireSession({ program, args: realArgs, cwd, env, sanitize, timeoutMs: 45_000 });
    s.start();
    sessions.push(s);
    return s;
  };

  const scenarioOutDir = path.join(FIXTURES_ROOT, slug);
  fs.rmSync(scenarioOutDir, { recursive: true, force: true });
  fs.mkdirSync(scenarioOutDir, { recursive: true });

  const scenarioStats = {};
  let initResult;
  let sessionNewResult;
  let mainSessionId;
  let toolPromptResp;
  let permissionScenarioPerms = 0;
  let loadColdFramesCount = { totalBeforeResponse: 0, kinds: {} };
  let resumeColdFramesCount = { totalBeforeResponse: 0, kinds: {} };
  let loadResponse = null;
  let resumeResponse = null;
  let forkResult = null;
  let closeResult = null;
  let steeringIdleResult = null;
  let steeringActiveResult = null;
  let subagentUpdateKinds = {};
  let subagentNotes = [];

  try {
    // 1) initialize + session/new (fresh MCP server per session/new call avoids server state conflicts)
    {
      const s = openSession();
      const initResp = await s.request('initialize', {
        protocolVersion: 1,
        clientCapabilities: { fs: { readTextFile: true, writeTextFile: true }, terminal: false },
        clientInfo: { name: 'wb-acp-spike-client', version: '1.0.0' },
      }, 30_000);
      if (!initResp?.result) {
        throw new Error(`initialize failed for ${slug}: ${JSON.stringify(initResp?.error || initResp).slice(0, 300)}; stderr=${s.stderrTail.slice(-400)}`);
      }
      initResult = initResp.result;
      await s.flush(150);
      s.drainFramesToFile(path.join(scenarioOutDir, '01-initialize.jsonl'));
      scenarioStats['01-initialize.jsonl'] = { frames: s.frames.length };

      s.clearFrames();
      const snResp = await s.request('session/new', { cwd, mcpServers }, 30_000);
      if (!snResp?.result?.sessionId) {
        throw new Error(`session/new failed for ${slug}: ${JSON.stringify(snResp?.error || snResp).slice(0, 400)}; stderr=${s.stderrTail.slice(-400)}`);
      }
      sessionNewResult = snResp.result;
      mainSessionId = snResp.result.sessionId;
      await s.flush(300);

      // Config option updates / legacy mode switch probes
      const cfgOpts = Array.isArray(snResp.result.configOptions) ? snResp.result.configOptions : [];
      const modeOpt = cfgOpts.find((c) => c.category === 'mode');
      if (modeOpt && Array.isArray(modeOpt.options) && modeOpt.options.length > 1) {
        const alt = modeOpt.options.find((o) => o.value !== modeOpt.currentValue && (o.value === 'plan' || o.value === 'default' || o.value === 'read-only')) || modeOpt.options.find((o) => o.value !== modeOpt.currentValue);
        await s.request('session/set_config_option', { sessionId: mainSessionId, configId: modeOpt.id, value: alt.value }, 15_000);
        if (modeOpt.currentValue !== undefined) {
          await s.request('session/set_config_option', { sessionId: mainSessionId, configId: modeOpt.id, value: modeOpt.currentValue }, 15_000);
        }
      } else if (snResp.result.modes && Array.isArray(snResp.result.modes.availableModes) && snResp.result.modes.availableModes.length > 1) {
        const curMode = snResp.result.modes.currentModeId;
        const alt = snResp.result.modes.availableModes.find((m) => m.id === 'plan') || snResp.result.modes.availableModes.find((m) => m.id !== curMode);
        await s.request('session/set_mode', { sessionId: mainSessionId, modeId: alt.id }, 15_000);
        await s.request('session/set_mode', { sessionId: mainSessionId, modeId: curMode }, 15_000);
      }
      await s.flush(250);
      s.drainFramesToFile(path.join(scenarioOutDir, '02-session-new-config.jsonl'));
      scenarioStats['02-session-new-config.jsonl'] = { frames: s.frames.length, configOptionsCount: cfgOpts.length };

      // 3) Tool execute + write/diff prompts
      s.clearFrames();
      s.updates = [];
      s.permissions = [];
      const s3bash = await s.request('session/prompt', { sessionId: mainSessionId, prompt: [{ type: 'text', text: 'WB_ACP_S3_BASH_MARKER run bash tool' }] }, 45_000);
      await s.flush(300);
      const s3write = await s.request('session/prompt', { sessionId: mainSessionId, prompt: [{ type: 'text', text: 'WB_ACP_S3_WRITE_MARKER write a small text file' }] }, 45_000);
      await s.flush(300);
      toolPromptResp = { bash: s3bash.result ?? s3bash.error, write: s3write.result ?? s3write.error };
      const s3Updates = [...s.updates];
      const s3Kinds = summarizeUpdates(s3Updates);
      const s3HasDiff = s3Updates.some((u) => JSON.stringify(u).includes('"diff"'));
      const s3PermCount = s.permissions.length;
      s.drainFramesToFile(path.join(scenarioOutDir, '03-prompt-tool-diff-usage.jsonl'));
      scenarioStats['03-prompt-tool-diff-usage.jsonl'] = { frames: s.frames.length, updateKinds: s3Kinds, hasDiffContent: s3HasDiff, permissionRequests: s3PermCount };

      // 4) Dedicated permission allow_once scenario
      s.clearFrames();
      s.permissions = [];
      const permMarker = slug === 'codex-acp' ? 'WB_ACP_S4_PERM_MARKER require escalated' : slug === 'claude-code-acp' ? 'WB_ACP_S4_PERM_MARKER mkdir perm dir' : 'WB_ACP_S4_PERM_MARKER run bash permission probe';
      const s4Resp = await s.request('session/prompt', { sessionId: mainSessionId, prompt: [{ type: 'text', text: permMarker }] }, 45_000);
      await s.flush(250);
      permissionScenarioPerms = s.permissions.length;
      s.drainFramesToFile(path.join(scenarioOutDir, '04-permission-allow-once.jsonl'));
      scenarioStats['04-permission-allow-once.jsonl'] = {
        frames: s.frames.length,
        permissionRequests: permissionScenarioPerms,
        promptResult: s4Resp.result ?? s4Resp.error,
        optionSets: s.permissions.map((p) => p.params?.options?.map((o) => ({ optionId: o.optionId, kind: o.kind, name: o.name })) ?? []),
      };

      // 7) fork / steering / subagent / close (same session)
      s.clearFrames();
      const forkResp = await s.request('session/fork', { sessionId: mainSessionId, cwd, mcpServers: [] }, 25_000);
      forkResult = forkResp?.result !== undefined ? forkResp.result : { error: forkResp?.error ?? { code: -1, message: 'timeout_or_no_response' } };

      const stIdle = await s.request('_session/steering', { sessionId: mainSessionId, prompt: [{ type: 'text', text: 'idle steering probe' }], _meta: { steering: { queue: 'steering', idleBehavior: 'promptRequired' } } }, 12_000);
      steeringIdleResult = stIdle?.result !== undefined ? stIdle.result : { error: stIdle?.error ?? { code: -1, message: 'timeout_or_no_response' } };

      if (initResult._meta?.steering?.supported === true) {
        state_resetSlow(mock);
        const pSlow = s.request('session/prompt', { sessionId: mainSessionId, prompt: [{ type: 'text', text: 'WB_ACP_SLOW_STEER_MARKER slow stream for active steering' }] }, 40_000);
        const startWait = Date.now();
        while (!mock.state.slowStreamStartedAt && Date.now() - startWait < 15_000) {
          await sleep(50);
        }
        await sleep(250); // ensure active turn registered after stream headers
        const stActive = await s.request('_session/steering', { sessionId: mainSessionId, prompt: [{ type: 'text', text: 'active steering message from WB spike' }], _meta: { steering: { queue: 'steering' } } }, 12_000);
        steeringActiveResult = stActive?.result !== undefined ? stActive.result : { error: stActive?.error ?? { code: -1, message: 'timeout_or_no_response' } };
        await pSlow;
        await s.flush(300);
      }

      // Subagent attempt (best-effort observation, recorded factually)
      s.updates = [];
      const subResp = await s.request('session/prompt', { sessionId: mainSessionId, prompt: [{ type: 'text', text: 'WB_ACP_SUBAGENT_MARKER delegate small task' }] }, 35_000);
      await s.flush(1_000);
      subagentUpdateKinds = summarizeUpdates(s.updates);
      const subKindsSet = Object.keys(subagentUpdateKinds);
      subagentNotes.push(`subagent prompt stopReason=${subResp.result?.stopReason ?? subResp.error?.message ?? 'unknown'}; observed sessionUpdate kinds: ${subKindsSet.join(', ') || '(none)'}`);
      if (subKindsSet.includes('subagent_update')) {
        subagentNotes.push('adapter emits standard sessionUpdate="subagent_update"');
      } else {
        subagentNotes.push('no standard sessionUpdate="subagent_update" observed in this probe; subagent work is surfaced via tool_call/tool_call_update cards and/or vendor _meta fields (inspect 07 jsonl raw frames)');
      }

      const closeResp = await s.request('session/close', { sessionId: mainSessionId }, 12_000);
      closeResult = closeResp?.result !== undefined ? closeResp.result : { error: closeResp?.error ?? { code: -1, message: 'timeout_or_no_response' } };

      s.drainFramesToFile(path.join(scenarioOutDir, '07-fork-steering-close-subagent.jsonl'));
      scenarioStats['07-fork-steering-close-subagent.jsonl'] = {
        frames: s.frames.length,
        forkResultSummary: summarizeResultShape(forkResult),
        steeringIdleResult,
        steeringActiveResult,
        closeResultSummary: summarizeResultShape(closeResult),
        subagentUpdateKinds,
      };
    }

    // Cold session/load and session/resume in fresh processes (measures real replay vs no-replay)
    {
      const sLoad = openSession();
      await sLoad.request('initialize', { protocolVersion: 1, clientCapabilities: { fs: { readTextFile: true, writeTextFile: true }, terminal: false }, clientInfo: { name: 'wb-acp-spike-load', version: '1.0.0' } }, 25_000);
      sLoad.clearFrames();
      loadResponse = await sLoad.request('session/load', { sessionId: mainSessionId, cwd, mcpServers: [] }, 30_000);
      await sLoad.flush(500);
      loadColdFramesCount = countUpdatesBetweenFrames(sLoad.frames, 'session/load');
      sLoad.drainFramesToFile(path.join(scenarioOutDir, '05-session-load.jsonl'));
      scenarioStats['05-session-load.jsonl'] = { frames: sLoad.frames.length, replayUpdatesBeforeResponse: loadColdFramesCount, responseKeys: Object.keys(loadResponse.result ?? {}) };
      await sLoad.close();
    }

    {
      const sResume = openSession();
      await sResume.request('initialize', { protocolVersion: 1, clientCapabilities: { fs: { readTextFile: true, writeTextFile: true }, terminal: false }, clientInfo: { name: 'wb-acp-spike-resume', version: '1.0.0' } }, 25_000);
      sResume.clearFrames();
      resumeResponse = await sResume.request('session/resume', { sessionId: mainSessionId, cwd, mcpServers: [] }, 30_000);
      await sResume.flush(500);
      resumeColdFramesCount = countUpdatesBetweenFrames(sResume.frames, 'session/resume');
      sResume.drainFramesToFile(path.join(scenarioOutDir, '06-session-resume.jsonl'));
      scenarioStats['06-session-resume.jsonl'] = { frames: sResume.frames.length, replayUpdatesBeforeResponse: resumeColdFramesCount, responseKeys: Object.keys(resumeResponse.result ?? {}), responseHasSessionId: Boolean(resumeResponse.result?.sessionId) };
      await sResume.close();
    }

    // Per-agent hard assertions (fail loudly if milestone missing rather than writing partial fixtures)
    const failures = [];
    const f04 = fs.readFileSync(path.join(scenarioOutDir, '04-permission-allow-once.jsonl'), 'utf8');
    if (permissionScenarioPerms < 1 || !f04.includes('"session/request_permission"')) failures.push('scenario 04 missing session/request_permission');
    if (!f04.includes('allow_once')) failures.push('scenario 04 missing allow_once option kind');
    const f03 = fs.readFileSync(path.join(scenarioOutDir, '03-prompt-tool-diff-usage.jsonl'), 'utf8');
    if (!f03.includes('"tool_call"')) failures.push('scenario 03 missing tool_call session/update');
    if (failures.length > 0) throw new Error(`capture milestone check failed for ${slug}: ${failures.join('; ')}`);

    const cfgOpts = Array.isArray(sessionNewResult.configOptions) ? sessionNewResult.configOptions : [];
    const initVer = initResult.agentInfo?.version || spec.fallbackVersion;
    const meta = {
      schemaVersion: 1,
      agentSlug: slug,
      agentName: initResult.agentInfo?.name || slug,
      agentTitle: initResult.agentInfo?.title ?? null,
      agentVersion: initVer,
      version: initVer,
      sdkVersion: spec.sdkVersion,
      adapterPackageVersion: spec.packageVersion,
      protocolVersion: initResult.protocolVersion,
      command: publicCommand,
      args: publicArgs,
      commandLine: [publicCommand, ...publicArgs],
      mcpServersInSessionNew: [{ name: 'wb-spike-mcp', transport: 'stdio', envNames: ['WB_MCP_PROBE_ENV'] }],
      capabilities: initResult.agentCapabilities,
      agentCapabilities: initResult.agentCapabilities,
      initializeMeta: initResult._meta ?? null,
      authMethodsCount: Array.isArray(initResult.authMethods) ? initResult.authMethods.length : 0,
      captureMethod: 'local_mock_loopback',
      externalPaidModelCalls: false,
      totalCostUsd: 0,
      loopbackMockRequests: mock.state.llmRequests,
      pathSanitization: { workdirPlaceholder: '$WORKDIR', tmpPlaceholder: '$TMPDIR' },
      recordedAt: new Date().toISOString(),
      scenarios: scenarioStats,
      findings: {
        hasConfigOptions: Array.isArray(sessionNewResult.configOptions),
        configOptionsCategories: cfgOpts.map((c) => ({ category: c.category ?? null, id: c.id, type: c.type, currentValue: c.currentValue ?? null })),
        hasLegacyModes: Boolean(sessionNewResult.modes),
        hasLegacyModels: Boolean(sessionNewResult.models),
        loadSession: Boolean(initResult.agentCapabilities?.loadSession),
        sessionCapabilities: initResult.agentCapabilities?.sessionCapabilities ?? null,
        promptUsageFieldPresent: Boolean(toolPromptResp?.bash && typeof toolPromptResp.bash === 'object' && 'usage' in toolPromptResp.bash),
        promptStopReasons: [toolPromptResp?.bash?.stopReason ?? null, toolPromptResp?.write?.stopReason ?? null],
        hasUsageUpdateInScenario3: Boolean(scenarioStats['03-prompt-tool-diff-usage.jsonl'].updateKinds?.usage_update),
        hasDiffContentInScenario3: Boolean(scenarioStats['03-prompt-tool-diff-usage.jsonl'].hasDiffContent),
        coldLoadReplay: loadColdFramesCount,
        coldResumeReplay: resumeColdFramesCount,
        forkSupported: forkResult && !forkResult.error ? true : false,
        closeSupported: closeResult && !closeResult.error ? true : false,
        steeringAdvertised: initResult._meta?.steering?.supported === true,
        steeringIdleResult,
        steeringActiveResult,
        subagentUpdateKinds,
        subagentNotes,
        permissionOptionSets: scenarioStats['04-permission-allow-once.jsonl'].optionSets,
      },
    };
    fs.writeFileSync(path.join(scenarioOutDir, 'meta.json'), JSON.stringify(meta, null, 2) + '\n', { mode: 0o600 });
    log(`[capture] ${slug} OK -> ${scenarioOutDir} (llm loopback requests cumulative=${mock.state.llmRequests})`);
    return { slug, meta, ok: true };
  } finally {
    for (const s of sessions) await s.close();
  }
}

function state_resetSlow(mock) {
  mock.state.slowStreamStartedAt = 0;
}

function summarizeResultShape(r) {
  if (!r || typeof r !== 'object') return String(r);
  if (r.error) return { errorCode: r.error.code, errorMessage: r.error.message, dataType: r.error.data === undefined ? 'absent' : typeof r.error.data };
  return { keys: Object.keys(r), sessionId: r.sessionId ?? null };
}

// ---------------------------------------------------------------------------
// Spike report generation from measured meta.json files
// ---------------------------------------------------------------------------

function extractSubagentEvidenceFromFixtures(slug) {
  const fp = path.join(FIXTURES_ROOT, slug, '07-fork-steering-close-subagent.jsonl');
  if (!fs.existsSync(fp)) return null;
  const rows = fs.readFileSync(fp, 'utf8').split(/\r?\n/).filter(Boolean).map((l) => JSON.parse(l));
  const updates = rows.filter((r) => r.frame?.method === 'session/update').map((r) => r.frame.params?.update).filter(Boolean);
  if (slug === 'omp-acp') {
    const tc = updates.find((u) => u.sessionUpdate === 'tool_call' && u.name === 'task');
    const tcus = updates.filter((u) => u.sessionUpdate === 'tool_call_update' && u.rawOutput?.details?.progress);
    const lastProg = tcus.length ? tcus[tcus.length - 1].rawOutput.details.progress : [];
    const statusesSeen = [...new Set(tcus.flatMap((u) => (u.rawOutput.details.progress || []).map((p) => p.status)))];
    return {
      carrier: 'task tool_call/tool_call_update rawOutput.details',
      taskToolKind: tc?.kind ?? null,
      rawInputShape: tc?.rawInput ? Object.keys(tc.rawInput) : [],
      progressIds: lastProg.map((p) => p.id),
      progressStatusesObserved: statusesSeen,
      asyncJobId: tcus.length ? tcus[tcus.length - 1].rawOutput.details.async?.jobId ?? null : null,
    };
  }
  if (slug === 'claude-code-acp') {
    const tc = updates.find((u) => u.sessionUpdate === 'tool_call' && (u._meta?.claudeCode?.toolName === 'Task' || u.title === 'Task' || u.kind === 'think'));
    const trUpdate = updates.find((u) => u.sessionUpdate === 'tool_call_update' && u._meta?.claudeCode?.toolResponse);
    const tr = trUpdate?._meta?.claudeCode?.toolResponse;
    return {
      carrier: '_meta.claudeCode on Task tool_call / tool_call_update',
      toolNameMeta: tc?._meta?.claudeCode?.toolName ?? null,
      toolCallKind: tc?.kind ?? null,
      hasToolResponse: Boolean(tr),
      agentId: tr?.agentId ?? null,
      toolResponseKeys: tr ? Object.keys(tr) : [],
    };
  }
  return { carrier: 'none observed in this probe run', toolCalls: updates.filter((u) => u.sessionUpdate === 'tool_call').length };
}

function generateSpikeMarkdown(metas, unavailableNotes) {
  const bySlug = Object.fromEntries(metas.map((m) => [m.agentSlug, m]));
  const lines = [];
  lines.push('# ACP v1 多 Harness 适配器真实线协议 Spike 报告（M1-ACP-01）');
  lines.push('');
  lines.push(`- 生成时间：${new Date().toISOString()}（由 \`scripts/spikes/capture-acp.mjs --execute --local-mock\` 自动生成实测数据）`);
  lines.push('- 录制方式：在临时 git 仓库与隔离 `HOME` / `PI_CODING_AGENT_DIR` / `CLAUDE_CONFIG_DIR` / `CODEX_HOME` 中启动**真实 ACP 适配器进程**，所有模型 HTTP 请求均指向 `127.0.0.1` 本地 OpenAI/Anthropic 兼容 mock server。');
  lines.push('- **付费模型调用：0 次；总成本：$0.00**（`externalPaidModelCalls=false, totalCostUsd=0`）；子进程环境设置 `HTTP_PROXY/HTTPS_PROXY/ALL_PROXY=http://127.0.0.1:9` + `NO_PROXY=127.0.0.1` 阻断一切意外外网请求，未开启 `--execute` 时脚本绝不 spawn 任何 agent 或发起模型请求。');
  lines.push(`- 录制到的异构 agent 数量：**${metas.length}**（阈值要求 ≥2）：${metas.map((m) => `\`${m.agentName}@${m.version}\``).join('、')}。`);
  lines.push('- 所有 fixture NDJSON 行格式为 `{"dir":"in"|"out","t":<ms>,"frame":{...JSON-RPC...}}`，且路径已脱敏为 `$WORKDIR` / `$TMPDIR` / `$USER_HOME` / `$ADAPTER_CACHE` 占位符。');
  lines.push('');

  lines.push('## 1. 被测 Agent 总览与能力快照');
  lines.push('');
  lines.push('| Agent slug | agentInfo.name / version | ACP SDK / 版本来源 | initialize 命令 | loadSession | sessionCapabilities | `_meta.steering` |');
  lines.push('| --- | --- | --- | --- | --- | --- | --- |');
  for (const m of metas) {
    const sc = m.findings.sessionCapabilities ? Object.keys(m.findings.sessionCapabilities).join(', ') : 'none';
    lines.push(`| \`${m.agentSlug}\` | \`${m.agentName}\` @ \`${m.version}\` | ${m.sdkVersion} (adapter ${m.adapterPackageVersion}) | \`${m.command} ${m.args.join(' ')}\` | ${m.findings.loadSession} | ${sc} | ${m.findings.steeringAdvertised ? JSON.stringify(m.initializeMeta?.steering) : '未声明（_meta.steering 不存在）'} |`);
  }
  lines.push('');

  lines.push('## 2. `session/new` configOptions / modes / models 实测结构差异');
  lines.push('');
  for (const m of metas) {
    const f = m.findings;
    lines.push(`### ${m.agentSlug}（${m.agentName}）`);
    lines.push(`- 返回字段：` + `configOptions=${f.hasConfigOptions}（数量 ${f.configOptionsCategories.length}），modes=${f.hasLegacyModes}，models=${f.hasLegacyModels}`);
    if (f.configOptionsCategories.length > 0) {
      lines.push(`- configOptions 列表：${f.configOptionsCategories.map((c) => `\`category=${c.category}, id=${c.id}, type=${c.type}, current=${JSON.stringify(c.currentValue)}\``).join('；')}`);
    }
    if (f.hasLegacyModels) {
      const mm = m; void mm;
      lines.push('- 注意：旧版 `models.availableModels` 的模型 key 名是 `modelId` / `currentModelId`（与 `configOptions` 的 `value` / `currentValue` 不同），driver 映射须分别处理。');
    }
    lines.push('');
  }
  lines.push('**跨 agent 共性结论与实现落点（`M1-ACP-02` `config-options.ts`）：**');
  lines.push('- `omp acp` 的 thinking 配置项 **`category` 是 `thought_level`，但 `id` 是 `thinking`**；Codex 在已知模型元数据下 **`category=thought_level` 对应 `id=reasoning_effort`**。因此查找 thinking 配置必须**优先按 `category === "thought_level"` 匹配，不能硬编码按 `id`**。');
  lines.push('- `claude-code-acp` **完全不返回 `configOptions`**，只返回 legacy `modes`（`default/acceptEdits/plan/dontAsk/bypassPermissions`）与 `models`（`default/opus/...`）。`session/set_mode` / `session/set_config_option` 分支必须按实际返回字段分流，不能盲发 `session/set_config_option`。');
  lines.push('- `session/set_config_option` 实测请求参数名为 **`configId`**（不是 `optionId`：`{sessionId, configId, value}`），`omp acp` 与 `codex-acp` 均成功返回 `{configOptions: [...]}` 全量最新配置快照；legacy 模式切换 `session/set_mode` 参数为 `{sessionId, modeId}`（`claude-code-acp` 实测成功）。');
  lines.push('- Codex 同时返回 `modes` 与 `configOptions`（字段有重叠但独立存在）；且 **`configOptions` 是否包含 `mode` / `thought_level` 依赖所选模型的元数据与 config.toml 预设**（fallback model `demo` 时只剩 `model` 一项）。');
  lines.push('');

  lines.push('## 3. Prompt、工具调用、diff、usage 与权限请求差异');
  lines.push('');
  for (const m of metas) {
    const f = m.findings;
    lines.push(`### ${m.agentSlug}`);
    lines.push(`- \`session/prompt\` 响应 stopReason 列表：${JSON.stringify(f.promptStopReasons)}；响应内是否带 \`usage\` 字段：**${f.promptUsageFieldPresent}**；场景 3 中是否收到 \`usage_update\` 通知：**${f.hasUsageUpdateInScenario3}**。`);
    lines.push(`- 是否观察到 ACP \`content: [{"type":"diff", ...}]\` 内容块：**${f.hasDiffContentInScenario3}**。`);
    lines.push(`- 权限请求 \`options\` 实测（optionId 与 kind 对照）：${JSON.stringify(f.permissionOptionSets)}`);
    lines.push('');
  }
  lines.push('**关键兼容性差异（直接影响 `M1-ACP-03` / `M1-ACP-04`）：**');
  lines.push('- **`optionId` 绝不等于 `kind`**：`omp acp` 的 `allow_once` 选项 `optionId="allow_once"`；而 `claude-code-acp` 是 `optionId="allow"`、`codex-acp` 是 `optionId="approved"`（`allow_always` 为 `"approved-execpolicy-amendment"` 等）。因此自动裁决必须**按 `option.kind === "allow_once"` 找选项、回传其原始 `optionId`**，绝不能伪造 `optionId: "allow_once"` 发给所有 adapter（与 `M1-ACP-04` 约束一致，实测证实其必要性）。');
  lines.push('- `claude-code-acp` 的 `session/request_permission` 在部分工具路径下字段布局与其它 adapter 存在细节差异；`tool_call` 初始 `rawInput` 可能先为空 `{}` 再在后续 `tool_call_update` 补齐，工具卡标题早期可能是泛化文案（如 `Terminal`），真实工具名在 `_meta.claudeCode.toolName` 或后续 update 中给出。');
  lines.push('- `omp acp` 与 `codex-acp` 发送 `usage_update`（`{used, size}`），`omp acp` 还在 `session/prompt` result 带 `usage`；`claude-code-acp` 本次实测既无 prompt result `usage` 也无 `usage_update`（`usageTokensReporting` 能力应按 adapter 实测降级，不能假设 ACP v1 一定有 usage）。');
  lines.push('- Codex `tool_call` 的 `rawInput` / `rawOutput` 是厂商 rich 对象（含 `process_id`、`turn_id`、`parsed_cmd`、`formatted_output` 等），而非 Claude/omp 的简单文本；解析输出时须支持 `content` 文本块优先、`rawOutput` 对象兜底摘要。');
  lines.push('');

  lines.push('## 4. `session/load`、`session/resume`、`session/fork`、`session/close` 实测');
  lines.push('');
  for (const m of metas) {
    const f = m.findings;
    lines.push(`- **${m.agentSlug}**（独立冷启动进程测量回放）：`);
    lines.push(`  - \`session/load\`：response 前收到回放/加载通知 **${f.coldLoadReplay.totalBeforeResponse} 条**（kinds: ${JSON.stringify(f.coldLoadReplay.kinds)}），响应 keys = ${JSON.stringify(m.scenarios['05-session-load.jsonl'].responseKeys)}。`);
    lines.push(`  - \`session/resume\`：response 前收到通知 **${f.coldResumeReplay.totalBeforeResponse} 条**（kinds: ${JSON.stringify(f.coldResumeReplay.kinds)}），响应 keys = ${JSON.stringify(m.scenarios['06-session-resume.jsonl'].responseKeys)}（是否含 sessionId：${m.scenarios['06-session-resume.jsonl'].responseHasSessionId}）。`);
  lines.push(`  - \`session/fork\`：${f.forkSupported ? '支持（返回新 sessionId）' : '不支持（返回 JSON-RPC 错误，详见 fixture 07）'}；\`session/close\`：${f.closeSupported ? '支持（返回空对象 `{}`）' : '不支持 / Method not found（见 fixture 07 错误对象）'}。`);
  }
  lines.push('');
  lines.push('**结论：**');
  lines.push('- 三家都声明 `loadSession: true`，冷启动 `session/load` 均在 response **之前**回放 `user_message_chunk` / `tool_call` / `tool_call_update` / `agent_message_chunk`（回放边界以 `session/load` 响应到达为准，回放帧含完整历史而非增量）。');
  lines.push('- 冷启动 `session/resume` 三家实测 response 前均为 **0 条历史回放通知**；且 **`session/resume` 响应在 `omp acp` 与 `codex-acp` 上省略 `sessionId` 字段**（仅返回 `configOptions`/`modes`，`claude-code-acp` 返回 `sessionId`）——因此 `M1-ACP-02` 在 `session/resume` 后必须使用**请求时传入的 sessionId**，不能依赖 response.sessionId 存在。');
  lines.push('- `fork` / `close` 与 `sessionCapabilities` 完全一致：`omp acp` 支持 `fork` 与 `close`；`claude-code-acp` 支持 `fork` 但不支持 `close`（返回 `-32601`）；`codex-acp` 支持 `close` 但不支持 `fork`（返回 `-32601`）。`fork` 响应格式亦不同（`omp` 返回 `{sessionId, configOptions, modes}`，`claude` 返回 `{sessionId, models, modes}`）。');
  lines.push('- 错误响应 `error.data` 类型不固定：`claude-code-acp` 是 `{method: "..."}` 对象，而 `codex-acp` 是字符串 `"session/fork"`（`error.message` 一个是 `"Method not found": ...` 一个是纯 `"Method not found"`）——错误分类必须优先看 `error.code === -32601`，不能解析 `message` 或假设 `data` 类型。');
  lines.push('');

  lines.push('## 5. Steering（`_session/steering`）实测差异');
  lines.push('');
  for (const m of metas) {
    lines.push(`- **${m.agentSlug}**：` + `idle 时响应 = \`${JSON.stringify(m.findings.steeringIdleResult)}\`；活跃 turn 时响应 = \`${m.findings.steeringActiveResult ? JSON.stringify(m.findings.steeringActiveResult) : '未测/不支持（无 _meta.steering 声明）'}\``);
  }
  lines.push('');
  lines.push('**结论（供 `M1-ACP-03` `steering.ts` 直接落地）：**');
  lines.push('- 只有 `omp acp` 在 `initialize` 返回 `_meta: { steering: { supported: true } }`；`claude-code-acp` 与 `codex-acp` 均无 `_meta.steering`，调用 `_session/steering` 返回 `-32601 Method not found`。因此 `activeSteering: "extension_prompt"` 只能在 `_meta.steering.supported === true` 时暴露。');
  lines.push('- **omp 19.8.15 的 `_meta.steering` 实际读取字段是 `queue`（`"steering"` | `"followUp"`，缺省 `"steering"`），不是 `idleBehavior`**（源码内嵌 JS 实测确认：`steeringQueueFromMeta` 检查 `e.steering.queue === "followUp"`）。带 `idleBehavior:"promptRequired"` 不会报错（未知键被忽略），omp 空闲时天然返回 `{outcome:"promptRequired", queue:"steering"}`、活跃 turn 内返回 `{outcome:"injected", queue:"steering"}`，异常时返回 `{outcome:"failed", reason}`。driver 解析须同时兼容 `injected` / `promptRequired` / `failed`（及卡面提到的 `startedNewTurn`）。');
  lines.push('');

  lines.push('## 6. Subagent 事件形态（`subagent_update` vs 工具卡/厂商 tag）');
  lines.push('');
  for (const m of metas) {
    const ev = extractSubagentEvidenceFromFixtures(m.agentSlug);
    lines.push(`- **${m.agentSlug}**：场景 ⑦ update kinds = \`${JSON.stringify(m.findings.subagentUpdateKinds)}\``);
    lines.push(`  - 结构化证据：\`${JSON.stringify(ev)}\``);
  }
  lines.push('');
  lines.push('**结论（全部基于本次录制帧实测）：**');
  lines.push('- 三家在 `session/update.sessionUpdate` 上均未发出新草案的 `"subagent_update"` 标签，子代理事件载体是**工具卡 + 厂商私有字段**：');
  lines.push('  1. `omp acp`：`task` 工具卡（`kind: "other"`，批量入参 `rawInput: {context, tasks[]}`）的 **`tool_call_update.rawOutput.details.progress[]`** 暴露每个子代理的 `id`（子代理 ID）、`status`（实测观察到 `pending → running → completed` 状态迁移）、`recentTools` / `recentOutput` / `toolCount` / `requests` / `tokens` / `cost` / `resolvedModel` / `contextTokens`，以及 `details.async.jobId`（与 progress id 相同）。映射 child session id 时应取 `progress[i].id` / `details.async.jobId`。');
  lines.push('  2. `claude-code-acp`：`Task` 工具卡（`kind: "think"`）的 **`_meta.claudeCode.toolName === "Task"`** 标识子代理工具，`tool_call_update._meta.claudeCode.toolResponse` 中携带 **`agentId`**（如录制中的子代理 id）、`prompt`、`content`、`totalDurationMs`、`usage`。');
  lines.push('  3. `codex-acp`：本次 `WB_ACP_SUBAGENT_MARKER` 探测回合只返回文本与 `usage_update`（未观察到子代理 `tool_call` 帧；工具列表里有 `multi_agent_v1` 工具/命名空间但未在本次参数下触发）——因此 `codex-acp` 的 `subagentObservation` 能力初始应保守标为 `\'summary_only\'` 或按后续专门多智能体 Spike 再收紧，不可凭工具名存在就声明完整 child session 观测。');
  lines.push('- `M1-ACP-03` 的 `SubagentTable` 与事件映射必须处理 announce-before-traffic，并把上述 `task`/`Task` 工具卡桥接成内部 `subagent_announced` / `subagent_state_changed` / `subagent_message`（同时保留未来标准 `subagent_update` 分支兼容）。');
  lines.push('');

  lines.push('## 7. MCP stdio 注入与厂商行为备注');
  lines.push('');
  lines.push('- `session/new` 携带本地 stdio MCP server（`{name, command, args, env:[{name,value}]}`）在三个 adapter 上均被接受并成功返回 `sessionId`（见各 agent `02-session-new-config.jsonl`）；stdio MCP 是 ACP 强制支持传输。Codex `mcpCapabilities` 实测 `{http: true, sse: false, acp: false}`（不支持 sse），omp 与 Claude `{http: true, sse: true}`。');
  lines.push('- Codex 新版已移除 `wire_api = "chat"`（实测报错 `` `wire_api = "chat"` is no longer supported ``），本地 mock 必须使用 `wire_api = "responses"`（Responses API SSE），`config.toml` 必须位于存在的 `CODEX_HOME` 下（不存在会直接退出并报错）。');
  lines.push('- Codex 使用自定义 provider 且模型名不在内置元数据表（如 `demo`）时会向 `agent_message_chunk` 注入一条 fallback metadata 警告文本；使用真实存在的内置模型 id（如 `gpt-5.3-codex`）配合本地 `base_url` 可避免该警告并完整拿到 `thought_level` 等 `configOptions`。');
  lines.push('');
  if (unavailableNotes.length > 0) {
    lines.push('## 8. 未测或缺失入口说明');
    lines.push('');
    for (const n of unavailableNotes) lines.push(`- ${n}`);
    lines.push('');
  }
  lines.push('## 附：Fixture 离线校验');
  lines.push('');
  lines.push('```bash');
  lines.push('node scripts/spikes/capture-acp.mjs --check-fixtures');
  lines.push('```');
  lines.push('');
  return lines.join('\n');
}

// ---------------------------------------------------------------------------
// Offline --check-fixtures validation
// ---------------------------------------------------------------------------

function validateFixturesOffline() {
  const errors = [];
  const fail = (m) => errors.push(m);

  if (!fs.existsSync(FIXTURES_ROOT)) {
    fail(`missing fixtures root ${FIXTURES_ROOT}`);
  } else {
    const manifestPath = path.join(FIXTURES_ROOT, 'manifest.json');
    if (!fs.existsSync(manifestPath)) fail('missing manifest.json');
    let manifest = null;
    try { manifest = JSON.parse(fs.readFileSync(manifestPath, 'utf8')); } catch (e) { fail(`manifest.json parse error: ${e.message}`); }

    if (manifest) {
      if (!Array.isArray(manifest.agents) || manifest.agents.length < 2) fail('manifest.agents must list >= 2 recorded agents');
      if (manifest.externalPaidModelCalls !== false) fail('manifest.externalPaidModelCalls must be false');
      if (manifest.totalCostUsd !== 0) fail('manifest.totalCostUsd must be 0');
      if (manifest.protocolVersion !== 1) fail('manifest.protocolVersion must be 1');

      const agentNames = new Set();
      for (const entry of manifest.agents || []) {
        const slug = typeof entry === 'string' ? entry : entry.slug;
        const dir = path.join(FIXTURES_ROOT, slug || '');
        if (!slug || !fs.existsSync(dir)) { fail(`agent dir missing for ${slug}`); continue; }
        const metaPath = path.join(dir, 'meta.json');
        if (!fs.existsSync(metaPath)) { fail(`${slug}: missing meta.json`); continue; }
        let meta;
        try { meta = JSON.parse(fs.readFileSync(metaPath, 'utf8')); } catch (e) { fail(`${slug}: meta.json parse error ${e.message}`); continue; }

        if (!meta.command || typeof meta.command !== 'string') fail(`${slug}: meta.command missing`);
        if (!Array.isArray(meta.args)) fail(`${slug}: meta.args must be array`);
        if (!meta.version || !meta.agentVersion) fail(`${slug}: meta.version/agentVersion missing`);
        if (!meta.sdkVersion) fail(`${slug}: meta.sdkVersion missing`);
        if (!meta.capabilities || typeof meta.capabilities !== 'object') fail(`${slug}: meta.capabilities snapshot missing`);
        if (meta.protocolVersion !== 1) fail(`${slug}: protocolVersion must be 1`);
        if (meta.captureMethod !== 'local_mock_loopback') fail(`${slug}: unexpected captureMethod ${meta.captureMethod}`);
        if (meta.externalPaidModelCalls !== false) fail(`${slug}: externalPaidModelCalls must be false`);
        if (meta.totalCostUsd !== 0) fail(`${slug}: totalCostUsd must be 0`);
        if (meta.agentName) agentNames.add(meta.agentName);

        for (const sf of SCENARIO_FILES) {
          const fp = path.join(dir, sf);
          if (!fs.existsSync(fp)) { fail(`${slug}: missing scenario file ${sf}`); continue; }
          const content = fs.readFileSync(fp, 'utf8');
          const lines = content.split(/\r?\n/).filter((l) => l.trim().length > 0);
          if (lines.length === 0) { fail(`${slug}: empty scenario file ${sf}`); continue; }
          const parsed = [];
          for (let i = 0; i < lines.length; i++) {
            try {
              const obj = JSON.parse(lines[i]);
              if (!['in', 'out'].includes(obj.dir) || typeof obj.t !== 'number' || !obj.frame || obj.frame.jsonrpc !== '2.0') {
                fail(`${slug}/${sf}:${i + 1}: line not in {dir,t,frame:jsonrpc} format`);
              }
              parsed.push(obj);
            } catch (e) {
              fail(`${slug}/${sf}:${i + 1}: invalid JSON (${e.message})`);
            }
          }

          // Privacy / secret redaction checks
          for (const bad of [/\/Users\//, /PRIVATE KEY-----/, /\bsk-ant-[A-Za-z0-9_-]{10,}/, /\bglpat-[A-Za-z0-9_-]{8,}/, /\bghp_[A-Za-z0-9]{12,}/]) {
            if (bad.test(content)) fail(`${slug}/${sf}: contains unredacted sensitive/personal pattern ${bad}`);
          }

          if (sf === '01-initialize.jsonl') {
            const hasInitReq = parsed.some((r) => r.dir === 'out' && r.frame.method === 'initialize');
            const hasInitRes = parsed.some((r) => r.dir === 'in' && r.frame.result?.protocolVersion === 1 && r.frame.result?.agentCapabilities);
            if (!hasInitReq || !hasInitRes) fail(`${slug}: 01 missing initialize request or protocolVersion=1 response`);
          }
          if (sf === '02-session-new-config.jsonl') {
            const hasSnReq = parsed.some((r) => r.dir === 'out' && r.frame.method === 'session/new');
            const hasSnRes = parsed.some((r) => r.dir === 'in' && r.frame.result?.sessionId);
            if (!hasSnReq || !hasSnRes) fail(`${slug}: 02 missing session/new request or sessionId response`);
          }
          if (sf === '03-prompt-tool-diff-usage.jsonl') {
            const hasPrompt = parsed.some((r) => r.dir === 'out' && r.frame.method === 'session/prompt');
            const hasToolCall = parsed.some((r) => r.frame.method === 'session/update' && r.frame.params?.update?.sessionUpdate === 'tool_call');
            const hasStop = parsed.some((r) => r.dir === 'in' && typeof r.frame.result?.stopReason === 'string');
            if (!hasPrompt || !hasToolCall || !hasStop) fail(`${slug}: 03 missing prompt/tool_call/stopReason evidence`);
          }
          if (sf === '04-permission-allow-once.jsonl') {
            const permReqs = parsed.filter((r) => r.dir === 'in' && r.frame.method === 'session/request_permission');
            if (permReqs.length === 0) fail(`${slug}: 04 missing incoming session/request_permission`);
            let foundValidAllowOnce = false;
            for (const pr of permReqs) {
              const opts = Array.isArray(pr.frame.params?.options) ? pr.frame.params.options : [];
              const responses = parsed.filter((r) => r.dir === 'out' && r.frame.id === pr.frame.id && r.frame.result);
              for (const rr of responses) {
                const selOptId = rr.frame.result?.outcome?.outcome === 'selected' ? rr.frame.result.outcome.optionId : undefined;
                const matchedOpt = opts.find((o) => o.optionId === selOptId);
                if (matchedOpt && matchedOpt.kind === 'allow_once') foundValidAllowOnce = true;
              }
            }
            if (!foundValidAllowOnce) fail(`${slug}: 04 has no response selecting an option with kind='allow_once' by its exact optionId`);
          }
        }
      }
      if (agentNames.size < 2) fail(`expected >= 2 distinct agentName values, got ${agentNames.size}`);
    }
  }

  if (!fs.existsSync(REPORT_PATH)) {
    fail('missing docs/research/acp-adapters-spike.md');
  } else {
    const doc = fs.readFileSync(REPORT_PATH, 'utf8');
    for (const kw of ['configOptions', 'steering', 'fork', 'load', 'subagent', 'omp', 'claude', 'codex']) {
      if (!doc.toLowerCase().includes(kw.toLowerCase())) fail(`spike report missing required topic '${kw}'`);
    }
  }

  if (errors.length > 0) {
    for (const e of errors) process.stderr.write(`[check-fixtures ERROR] ${e}\n`);
    process.stderr.write(`ACP fixture check FAILED with ${errors.length} error(s).\n`);
    process.exit(1);
  }
  log('ACP v1 fixtures OK: >=2 heterogeneous real agents, meta.json + 7 scenarios each, allow_once permission verified, redaction clean, report present.');
}

async function executeCapture(opts) {
  if (process.env.WB_RUN_LIVE_MODEL_TESTS !== '1') {
    process.stderr.write('Refusing --execute without explicit WB_RUN_LIVE_MODEL_TESTS=1 (double opt-in guard; zero processes spawned).\n');
    process.exit(2);
  }
  if (opts.live) {
    process.stderr.write('--live mode is intentionally not run by autonomous agents (paid model spend guard). Use --execute --local-mock ($0 loopback).\n');
    process.exit(2);
  }

  installKillHooks();
  const adapters = ensureAdapterPackages();
  const ompBin = findOmpBinary();
  const unavailableNotes = [];
  const agentSpecs = [];

  if (ompBin) {
    let ompVer = '19.8.15';
    try { ompVer = execFileSync(ompBin, ['--version'], { encoding: 'utf8' }).trim().replace(/^omp\//, ''); } catch {}
    agentSpecs.push({ slug: 'omp-acp', program: ompBin, fallbackVersion: ompVer, sdkVersion: `omp-embedded-acp-v1/${ompVer}`, packageVersion: ompVer });
  } else {
    unavailableNotes.push('omp binary not found on PATH or Tern managed path; omp acp baseline NOT recorded.');
  }

  agentSpecs.push({ slug: 'claude-code-acp', fallbackVersion: adapters.claude.packageVersion, sdkVersion: adapters.claude.sdkVersion, packageVersion: adapters.claude.packageVersion });
  agentSpecs.push({ slug: 'codex-acp', fallbackVersion: adapters.codex.packageVersion, sdkVersion: adapters.codex.sdkVersion, packageVersion: adapters.codex.packageVersion });

  const mock = await startLoopbackMock();
  const rootBase = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-acp-capture-'));
  const metas = [];

  try {
    for (const spec of agentSpecs) {
      try {
        const r = await captureOneAgent({ spec, adapters, mock, rootBase });
        metas.push(r.meta);
      } catch (e) {
        const msg = String(e?.message || e);
        log(`[capture WARN] ${spec.slug} failed: ${msg}`);
        unavailableNotes.push(`Agent \`${spec.slug}\` recording failed and was explicitly marked unavailable (not silently skipped): ${redactSecretsInText(msg).slice(0, 300)}`);
      }
    }
  } finally {
    await mock.close();
  }

  if (metas.length < 2) {
    process.stderr.write(`Fewer than 2 real heterogeneous ACP agents captured (${metas.length}); refusing to write passing manifest.\n`);
    process.exit(1);
  }

  fs.mkdirSync(FIXTURES_ROOT, { recursive: true });
  const manifest = {
    schemaVersion: 1,
    protocolVersion: 1,
    captureMethod: 'local_mock_loopback',
    externalPaidModelCalls: false,
    totalCostUsd: 0,
    recordedAt: new Date().toISOString(),
    loopbackOnly: true,
    sdkPinForClient: '2.16.1',
    agents: metas.map((m) => ({ slug: m.agentSlug, agentName: m.agentName, version: m.version, sdkVersion: m.sdkVersion, directory: m.agentSlug, scenarioFiles: SCENARIO_FILES })),
    unavailableAgents: unavailableNotes,
  };
  fs.writeFileSync(path.join(FIXTURES_ROOT, 'manifest.json'), JSON.stringify(manifest, null, 2) + '\n', { mode: 0o600 });
  fs.mkdirSync(path.dirname(REPORT_PATH), { recursive: true });
  fs.writeFileSync(REPORT_PATH, generateSpikeMarkdown(metas, unavailableNotes), 'utf8');
  log(`Wrote manifest + ${metas.length} agent fixtures + ${REPORT_PATH}`);

  // Self-verify offline immediately after writing
  validateFixturesOffline();
}

function printPlan() {
  const ompBin = findOmpBinary();
  log('M1-ACP-01 ACP wire behavior capture script (dry-run: no agent processes spawned, 0 model requests).');
  log('');
  log('Planned real heterogeneous ACP agents (>=2 required):');
  log(`  1. omp-acp          : program=${ompBin ?? '(NOT FOUND)'} args=['acp', '--model', 'demo/demo'] (OpenAI chat completions loopback mock via models.yml)`);
  log(`  2. claude-code-acp  : @zed-industries/claude-code-acp@${CLAUDE_ACP_VERSION} (isolated npm cache in os.tmpdir(), Anthropic Messages loopback mock via ANTHROPIC_BASE_URL)`);
  log(`  3. codex-acp        : @zed-industries/codex-acp@${CODEX_ACP_VERSION} native binary (OpenAI Responses API loopback mock via CODEX_HOME/config.toml wire_api="responses")`);
  log('');
  log('Scenarios per agent:');
  for (const f of SCENARIO_FILES) log(`  - ${f}`);
  log('');
  log('Gates:');
  log('  --check-fixtures                    Offline verification only (works without env vars).');
  log('  WB_RUN_LIVE_MODEL_TESTS=1 ... --execute --local-mock   Real adapters + 127.0.0.1 mock LLM (USD $0, paid calls = 0).');
}

function parseArgs(argv) {
  const opts = { mode: 'dry-run', live: false, localMock: true };
  for (const a of argv) {
    if (a === '--check-fixtures') opts.mode = 'check';
    else if (a === '--rebuild-report') opts.mode = 'rebuild-report';
    else if (a === '--execute') opts.mode = 'execute';
    else if (a === '--dry-run') opts.mode = 'dry-run';
    else if (a === '--live') opts.live = true;
    else if (a === '--local-mock') opts.localMock = true;
    else if (a === '--help' || a === '-h') opts.mode = 'help';
    else { process.stderr.write(`Unknown argument: ${a}\n`); process.exit(2); }
  }
  return opts;
}

async function main() {
  const opts = parseArgs(process.argv.slice(2));
  if (opts.mode === 'help' || opts.mode === 'dry-run') {
    printPlan();
    return;
  }
  if (opts.mode === 'check') {
    validateFixturesOffline();
    return;
  }
  if (opts.mode === 'rebuild-report') {
    const manifest = JSON.parse(fs.readFileSync(path.join(FIXTURES_ROOT, 'manifest.json'), 'utf8'));
    const metas = manifest.agents.map((a) => JSON.parse(fs.readFileSync(path.join(FIXTURES_ROOT, a.slug, 'meta.json'), 'utf8')));
    fs.writeFileSync(REPORT_PATH, generateSpikeMarkdown(metas, manifest.unavailableAgents || []), 'utf8');
    log('Rebuilt spike report offline from meta.json files.');
    return;
  }
  await executeCapture(opts);
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main().catch((err) => {
    process.stderr.write(`capture-acp failed: ${err instanceof Error ? err.stack || err.message : String(err)}\n`);
    process.exit(1);
  });
}
