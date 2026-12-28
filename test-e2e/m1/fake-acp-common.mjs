import fs from 'node:fs';
import path from 'node:path';
import readline from 'node:readline';
import { spawnSync } from 'node:child_process';

export function runDialectAcpServer(opts) {
  const storeDir = process.env.FAKE_ACP_STATE_DIR || path.join(process.env.TMPDIR || '/tmp', 'fake-acp-store');
  fs.mkdirSync(storeDir, { recursive: true });
  const counterFile = path.join(storeDir, `counter-${opts.dialect}.txt`);
  const promptLogFile = process.env.FAKE_ACP_PROMPT_LOG || '';
  const crashArmFile = process.env.FAKE_ACP_CRASH_ARM_FILE || '';
  const sideLogFile = process.env.FAKE_ACP_SIDE_LOG || '';

  function nextCounter() {
    let n = 1;
    try { if (fs.existsSync(counterFile)) n = Number(fs.readFileSync(counterFile, 'utf8')) + 1; } catch {}
    fs.writeFileSync(counterFile, String(n));
    return n;
  }

  function logPrompt(entry) {
    if (!promptLogFile) return;
    try { fs.appendFileSync(promptLogFile, JSON.stringify({ agent: opts.dialect, pid: process.pid, ts: Date.now(), ...entry }) + '\n'); } catch {}
  }

  function logSide(entry) {
    if (!sideLogFile) return;
    try { fs.appendFileSync(sideLogFile, JSON.stringify({ agent: opts.dialect, pid: process.pid, ts: Date.now(), ...entry }) + '\n'); } catch {}
  }

  function storePathFor(sid) {
    return path.join(storeDir, `acp-${opts.dialect}-${sid}.json`);
  }

  function loadSessionRec(sid, cwd) {
    const fp = storePathFor(sid);
    if (fs.existsSync(fp)) {
      try { return JSON.parse(fs.readFileSync(fp, 'utf8')); } catch {}
    }
    return { sessionId: sid, dialect: opts.dialect, cwd: cwd || process.cwd(), history: [], nextSeq: 0, mcpServersSeen: [] };
  }

  function saveSessionRec(rec) {
    const fp = storePathFor(rec.sessionId);
    const tmp = `${fp}.${process.pid}.tmp`;
    fs.writeFileSync(tmp, JSON.stringify(rec, null, 2));
    fs.renameSync(tmp, fp);
  }

  const sessions = new Map();
  let currentPrompt = null;
  const configOptions = () => [
    { id: 'model', name: 'Model', category: 'model', type: 'select', currentValue: 'm1', options: [{ value: 'm1', name: 'Model 1' }] },
    { id: opts.thinkingId, name: 'Thinking', category: 'thought_level', type: 'select', currentValue: 'medium', options: [{ value: 'medium', name: 'Medium' }, { value: 'low', name: 'Low' }] },
  ];
  const legacyModes = { currentModeId: 'default', availableModes: [{ id: 'default', name: 'Default' }, { id: 'plan', name: 'Plan' }] };

  function send(obj) {
    try { process.stdout.write(JSON.stringify(obj) + '\n'); } catch {}
  }
  function notify(method, params) { send({ jsonrpc: '2.0', method, params }); }
  function update(sid, u) { notify('session/update', { sessionId: sid, update: u }); }

  function finishPrompt(stopReason) {
    if (!currentPrompt) return;
    const p = currentPrompt;
    currentPrompt = null;
    if (p.timer) clearTimeout(p.timer);
    send({ jsonrpc: '2.0', id: p.id, result: { stopReason } });
  }

  function emitToolDialect(sid, toolTitle, kind, outputText) {
    const tcId = `tc_${opts.dialect}_${Math.random().toString(36).slice(2, 8)}`;
    update(sid, { sessionUpdate: 'tool_call', toolCallId: tcId, name: toolTitle, title: toolTitle, kind });
    update(sid, { sessionUpdate: 'tool_call_update', toolCallId: tcId, status: 'completed', rawOutput: outputText, content: [{ type: 'content', content: { type: 'text', text: outputText.slice(0, 300) } }] });
  }

  function runDirectives(rec, text) {
    const cwd = rec.cwd;
    const parts = [];
    let toolToUse = opts.runTool;
    if (text.includes('[[ACP_A_PARTIAL_FIX]]')) {
      toolToUse = opts.editTool;
      // Partial fix: fix src/calc.js add properly, add a note artifact for downstream reviewer
      try {
        fs.writeFileSync(
          path.join(cwd, 'src', 'calc.js'),
          "/**\n * @param {number} a\n * @param {number} b\n * @returns {number}\n */\nexport function add(a, b) {\n  return a + b;\n}\n\nexport function sub(a, b) {\n  return a - b;\n}\n",
        );
        fs.writeFileSync(path.join(cwd, 'partial-progress.txt'), 'ACP-A partial fix applied to src/calc.js; review still needed\n');
      } catch {}
      emitToolDialect(rec.sessionId, opts.editTool, 'edit', 'wrote src/calc.js and partial-progress.txt');
      toolToUse = opts.runTool;
    }
    if (text.includes('[[ACP_B_REVIEW]]')) {
      toolToUse = opts.editTool;
      try {
        fs.writeFileSync(path.join(cwd, 'review-marker.txt'), 'reviewed by codex-like dialect\n');
      } catch {}
      emitToolDialect(rec.sessionId, opts.editTool, 'edit', 'created review-marker.txt');
      toolToUse = opts.runTool;
    }

    if (text.includes('[[ACP_A_PARTIAL_FIX]]') || text.includes('[[ACP_B_REVIEW]]') || text.includes('[[RUN_TESTS_DIRECTIVE]]')) {
      const t = spawnSync(process.execPath, ['--test'], { cwd, encoding: 'utf8', timeout: 15_000 });
      emitToolDialect(rec.sessionId, toolToUse, 'execute', `exit=${t.status}`);
      parts.push(`tool ${toolToUse} exit=${t.status}; ${t.status === 0 ? 'TEST SUITE PASSED CLEANLY marker-green-882' : 'test suite still failing marker-red-441'}; partial summary digest alpha-beta-gamma`);
      if (text.includes('[[ACP_A_PARTIAL_FIX]]')) {
        parts.push('partial progress note: fixed calc addition, left review-marker for next reviewer review-token-321');
      }
      if (text.includes('[[ACP_B_REVIEW]]')) {
        parts.push('review complete verdict approved-by-reviewer-654');
      }
    } else {
      emitToolDialect(rec.sessionId, opts.readTool, 'read', 'read files ok');
      parts.push(`reply from ${opts.dialect}: ${text.slice(0, 90)}`);
    }

    if (text.includes('[[SIM_COMPACT]]')) {
      update(rec.sessionId, { sessionUpdate: 'compaction_update', compactionId: 'cmp_sim_1', status: 'completed', summary: [{ type: 'text', text: 'Simulated compaction summary preserving goal and ADRs delta-marker-778' }] });
      parts.push('compaction simulated after summary');
    }

    update(rec.sessionId, { sessionUpdate: 'plan', entries: [{ content: 'handoff step remaining', status: 'in_progress', priority: 'high' }] });

    const reply = parts.join(' | ');
    rec.history.push({ role: 'assistant', text: reply, seq: ++rec.nextSeq });
    saveSessionRec(rec);
    update(rec.sessionId, { sessionUpdate: 'agent_message_chunk', content: { type: 'text', text: reply.slice(0, 400) } });
  }

  const rl = readline.createInterface({ input: process.stdin });
  rl.on('line', (line) => {
    if (!line.trim()) return;
    let m;
    try { m = JSON.parse(line); } catch { return; }

    if (m.method && m.id !== undefined) {
      switch (m.method) {
        case 'initialize': {
          send({
            jsonrpc: '2.0',
            id: m.id,
            result: {
              protocolVersion: 1,
              agentCapabilities: {
                loadSession: true,
                promptCapabilities: { image: false, embeddedContext: true },
                mcpCapabilities: { http: false, sse: false },
                sessionCapabilities: { close: {}, resume: {}, fork: {} },
              },
              agentInfo: { name: `fake-${opts.dialect}`, version: '1.0.0' },
            },
          });
          return;
        }
        case 'session/new': {
          const sid = `${opts.dialect}_sess_${nextCounter()}_${Math.random().toString(36).slice(2, 6)}`;
          const mcpNames = Array.isArray(m.params.mcpServers) ? m.params.mcpServers.map((s) => String(s?.name ?? '')) : [];
          const rec = {
            sessionId: sid,
            dialect: opts.dialect,
            cwd: m.params.cwd,
            history: [],
            nextSeq: 0,
            mcpServersSeen: mcpNames,
          };
          sessions.set(sid, rec);
          saveSessionRec(rec);
          logSide({ kind: 'session_new', sessionId: sid, mcpServers: mcpNames });
          const r = { sessionId: sid, configOptions: configOptions() };
          if (opts.legacyModes) r.modes = legacyModes;
          send({ jsonrpc: '2.0', id: m.id, result: r });
          return;
        }
        case 'session/load': {
          const sid = m.params.sessionId;
          const rec = loadSessionRec(sid, m.params.cwd);
          sessions.set(sid, rec);
          for (const item of rec.history) {
            update(sid, {
              sessionUpdate: item.role === 'user' ? 'user_message_chunk' : 'agent_message_chunk',
              content: { type: 'text', text: item.text },
            });
          }
          logSide({ kind: 'session_load_replay', sessionId: sid, replayCount: rec.history.length });
          const r = { sessionId: sid, configOptions: configOptions() };
          if (opts.legacyModes) r.modes = legacyModes;
          send({ jsonrpc: '2.0', id: m.id, result: r });
          return;
        }
        case 'session/resume': {
          const sid = m.params.sessionId;
          const rec = loadSessionRec(sid, m.params.cwd);
          sessions.set(sid, rec);
          logSide({ kind: 'session_resume', sessionId: sid });
          const r = { configOptions: configOptions() };
          if (!opts.omitSessionIdOnResume) r.sessionId = sid;
          if (opts.legacyModes) r.modes = legacyModes;
          send({ jsonrpc: '2.0', id: m.id, result: r });
          return;
        }
        case 'session/set_config_option': {
          const cfgId = m.params.configId;
          const val = m.params.value;
          const next = configOptions().map((o) => (o.id === cfgId ? { ...o, currentValue: val } : o));
          send({ jsonrpc: '2.0', id: m.id, result: { configOptions: next } });
          return;
        }
        case 'session/set_mode':
          send({ jsonrpc: '2.0', id: m.id, result: {} });
          return;
        case 'session/fork': {
          const srcSid = m.params.sessionId;
          const src = sessions.get(srcSid) || loadSessionRec(srcSid, m.params.cwd);
          if (crashArmFile && fs.existsSync(crashArmFile)) {
            try {
              const arm = JSON.parse(fs.readFileSync(crashArmFile, 'utf8'));
              if (arm && arm.kind === 'fork') {
                const forkedSid = `${opts.dialect}_forked_${nextCounter()}_${Math.random().toString(36).slice(2, 6)}`;
                const forkRec = { ...src, sessionId: forkedSid, history: [...src.history], nextSeq: src.nextSeq };
                saveSessionRec(forkRec);
                fs.unlinkSync(crashArmFile);
                logSide({ kind: 'fork_side_effect_written_response_withheld', srcSessionId: srcSid, forkedSessionId: forkedSid });
                if (arm.readyFile) fs.writeFileSync(arm.readyFile, JSON.stringify({ forkedSessionId: forkedSid, srcSessionId: srcSid, pid: process.pid, at: Date.now() }));
                // Side effect (forked native session) created on disk, but RPC response withheld until Core SIGKILL.
                return;
              }
            } catch {}
          }
          const newSid = `${opts.dialect}_fork_${nextCounter()}_${Math.random().toString(36).slice(2, 6)}`;
          const rec = { ...src, sessionId: newSid, history: [...src.history], nextSeq: src.nextSeq };
          sessions.set(newSid, rec);
          saveSessionRec(rec);
          logSide({ kind: 'session_fork', sessionId: newSid, from: srcSid });
          const r = { sessionId: newSid, configOptions: configOptions() };
          send({ jsonrpc: '2.0', id: m.id, result: r });
          return;
        }
        case 'session/prompt': {
          const sid = m.params.sessionId;
          const rec = sessions.get(sid) || loadSessionRec(sid, m.params.cwd);
          sessions.set(sid, rec);
          const text = (m.params.prompt || []).filter((b) => b.type === 'text').map((b) => b.text).join('\n');
          rec.history.push({ role: 'user', text, seq: ++rec.nextSeq });
          saveSessionRec(rec);
          const marker = (text.match(/wb-delivery:[A-Za-z0-9_-]+/) || [null])[0];
          logPrompt({ sessionId: sid, text, marker });

          if (crashArmFile && fs.existsSync(crashArmFile)) {
            try {
              const arm = JSON.parse(fs.readFileSync(crashArmFile, 'utf8'));
              if (arm && arm.kind === 'prompt' && text.includes(String(arm.match))) {
                fs.unlinkSync(crashArmFile);
                logSide({ kind: 'acp_prompt_response_withheld', sessionId: sid, deliveryMarker: marker });
                if (arm.readyFile) fs.writeFileSync(arm.readyFile, JSON.stringify({ sessionId: sid, deliveryMarker: marker, pid: process.pid, at: Date.now() }));
                // Prompt persisted in native session history above; withhold JSON-RPC response to session/prompt.
                return;
              }
            } catch {}
          }

          currentPrompt = { id: m.id, timer: null };
          currentPrompt.timer = setTimeout(() => {
            try { runDirectives(rec, text); } catch (e) { logSide({ kind: 'directive_error', error: String(e) }); }
            finishPrompt('end_turn');
          }, 25);
          return;
        }
        case 'session/close':
          finishPrompt('cancelled');
          send({ jsonrpc: '2.0', id: m.id, result: {} });
          return;
        default:
          send({ jsonrpc: '2.0', id: m.id, error: { code: -32601, message: 'Method not found: ' + m.method } });
          return;
      }
    } else if (m.method === 'session/cancel') {
      finishPrompt('cancelled');
    }
  });

  process.stdin.on('end', () => process.exit(0));
  process.stdin.on('close', () => process.exit(0));
  process.on('SIGTERM', () => process.exit(0));
  process.on('SIGINT', () => process.exit(0));
}
