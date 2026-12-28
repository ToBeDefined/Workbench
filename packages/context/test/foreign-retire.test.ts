import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { createHash } from 'node:crypto';
import { DatabaseSync } from 'node:sqlite';
import { afterEach, describe, expect, it } from 'vitest';
import { ContextStore } from '../src/store.js';
import { runMigrations } from '@wb/storage/migrate';
import { openDatabase, closeDatabase } from '@wb/storage/db';
import { importClaudeToOmp, ForeignImportError } from '../src/import-claude.js';
import { importForeignSession } from '../src/foreign-import.js';
import { shouldRetireNativeBinding, selectContextStrategy, SUPPORTED_CONTEXT_STRATEGIES } from '../src/retire-policy.js';

const dirs: string[] = [];
const dbs: DatabaseSync[] = [];

afterEach(() => {
  while (dbs.length) {
    try { closeDatabase(dbs.pop()!); } catch {}
  }
  while (dirs.length) {
    try { fs.rmSync(dirs.pop()!, { recursive: true, force: true }); } catch {}
  }
});

function makeTmpDir(): string {
  const d = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-fimp-test-'));
  dirs.push(d);
  return d;
}

function makeClaudeJsonl(dir: string): string {
  const p = path.join(dir, 'claude-session.jsonl');
  const lines = [
    JSON.stringify({ type: 'summary', summary: 'Test Claude session header' }),
    JSON.stringify({ type: 'user', uuid: 'u1', sessionId: 'claude_src_sess_42', timestamp: '2026-01-01T00:00:00Z', message: { role: 'user', content: 'Please add feature X' } }),
    JSON.stringify({ type: 'assistant', uuid: 'a1', sessionId: 'claude_src_sess_42', timestamp: '2026-01-01T00:00:01Z', message: { role: 'assistant', content: [{ type: 'text', text: 'Adding X now' }] } }),
  ];
  fs.writeFileSync(p, lines.join('\n') + '\n', 'utf8');
  return p;
}

function makeFakeOmp(dir: string, behavior: 'ok' | 'nonzero' | 'sleep' | 'missing_out' = 'ok'): { exe: string; callsFile: string; argvFile: string; pidFile: string; outDir: string } {
  const exe = path.join(dir, 'fake-omp');
  const callsFile = path.join(dir, `calls-${behavior}.count`);
  const argvFile = path.join(dir, `argv-${behavior}.json`);
  const pidFile = path.join(dir, `pid-${behavior}.txt`);
  const outDir = path.join(dir, `sessions-out-${behavior}`);
  fs.mkdirSync(outDir, { recursive: true });

  const script = `#!/usr/bin/env node
const fs = require('node:fs');
const path = require('node:path');
const argv = process.argv.slice(2);
fs.appendFileSync(${JSON.stringify(callsFile)}, '1\\n');
fs.writeFileSync(${JSON.stringify(argvFile)}, JSON.stringify(argv));
fs.writeFileSync(${JSON.stringify(pidFile)}, String(process.pid));

const behavior = ${JSON.stringify(behavior)};
if (behavior === 'nonzero') {
  process.stderr.write('simulated import failure stderr');
  process.exit(7);
}
if (behavior === 'sleep') {
  setTimeout(() => { process.stdout.write('never'); }, 30000);
  return;
}
if (behavior === 'missing_out') {
  process.stdout.write('done without path output\\n');
  return;
}
const outPath = path.join(${JSON.stringify(outDir)}, 'imported_fake_omp_session.jsonl');
fs.mkdirSync(path.dirname(outPath), { recursive: true });
fs.writeFileSync(outPath, JSON.stringify({ type: 'session', version: 3, id: 'imp_1', cwd: argv[argv.length - 1] }) + '\\n');
process.stdout.write(outPath + '\\n');
`;
  fs.writeFileSync(exe, script, { mode: 0o755 });
  fs.chmodSync(exe, 0o755);
  return { exe, callsFile, argvFile, pidFile, outDir };
}

describe('importClaudeToOmp official CLI invocation and source integrity', () => {
  it('invokes exact argv [session, import-claude, <src>, --cwd, <dir>], parses stdout session path, never modifies source file byte', async () => {
    const d = makeTmpDir();
    const work = path.join(d, 'work');
    fs.mkdirSync(work);
    const src = makeClaudeJsonl(d);
    const beforeSha = createHash('sha256').update(fs.readFileSync(src)).digest('hex');
    const fake = makeFakeOmp(d, 'ok');

    const db = openDatabase(path.join(d, 'ctx.db'));
    runMigrations(db, { upToVersion: 2 });
    dbs.push(db);
    const contextStore = new ContextStore(db, { now: () => 1_700_000_000_000 });

    const res = await importClaudeToOmp({
      sourceJsonlPath: src,
      targetCwd: work,
      ompBinaryPath: fake.exe,
      env: { PATH: process.env.PATH },
      contextStore,
      threadId: 'th_import_1',
      targetBindingId: 'bind_target_new',
    });

    expect(res.ok).toBe(true);
    expect(res.strategy).toBe('foreign_import_to_omp');
    expect(res.args).toEqual(['session', 'import-claude', src, '--cwd', work]);
    expect(res.args).toEqual(JSON.parse(fs.readFileSync(fake.argvFile, 'utf8')));
    expect(fs.existsSync(res.sessionFilePath)).toBe(true);
    expect(res.sessionFilePath).toBe(res.sessionPath);
    expect(res.sourceSessionId).toBe('claude_src_sess_42');
    expect(res.sourceUnchanged).toBe(true);
    expect(res.sourceSha256Before).toBe(beforeSha);

    const afterSha = createHash('sha256').update(fs.readFileSync(src)).digest('hex');
    expect(afterSha).toBe(beforeSha); // source file zero byte modification

    // Provenance recorded in ContextStore with signed thinking note
    expect(res.provenanceRecorded).toBe(true);
    const block = contextStore.getLatestBlock('th_import_1', 'foreign_session_import');
    expect(block).toBeDefined();
    const content = block!.content as Record<string, unknown>;
    expect(content.sourceHarness).toBe('claude');
    expect(content.sourceSessionId).toBe('claude_src_sess_42');
    expect(content.targetSessionFile).toBe(res.sessionFilePath);
    expect(String(content.signedThinkingNote)).toContain('签名 thinking');
  });

  it('rejects missing/invalid JSONL before spawning omp, surfaces non-zero exit, timeout kills child group, missing output path rejected', async () => {
    const d = makeTmpDir();
    const work = path.join(d, 'work');
    fs.mkdirSync(work);
    const fake = makeFakeOmp(d, 'ok');

    // Missing source
    await expect(importClaudeToOmp({ sourceJsonlPath: path.join(d, 'missing.jsonl'), targetCwd: work, ompBinaryPath: fake.exe, env: { PATH: process.env.PATH } }))
      .rejects.toBeInstanceOf(ForeignImportError);
    expect(fs.existsSync(fake.callsFile)).toBe(false); // fake never spawned

    // Invalid first-line JSON
    const badJsonl = path.join(d, 'bad.jsonl');
    fs.writeFileSync(badJsonl, 'this is not json\n{}\n');
    await expect(importClaudeToOmp({ sourceJsonlPath: badJsonl, targetCwd: work, ompBinaryPath: fake.exe, env: { PATH: process.env.PATH } }))
      .rejects.toMatchObject({ code: 'INVALID_INPUT', reasonCode: 'source_first_line_invalid_json' });
    expect(fs.existsSync(fake.callsFile)).toBe(false);

    // Non-zero exit
    const fakeNz = makeFakeOmp(d, 'nonzero');
    await expect(importClaudeToOmp({ sourceJsonlPath: makeClaudeJsonl(d), targetCwd: work, ompBinaryPath: fakeNz.exe, env: { PATH: process.env.PATH } }))
      .rejects.toMatchObject({ code: 'INFRA_ERROR', reasonCode: 'import_claude_nonzero_exit' });

    // Timeout kills child
    const fakeSleep = makeFakeOmp(d, 'sleep');
    await expect(importClaudeToOmp({
      sourceJsonlPath: makeClaudeJsonl(d), targetCwd: work, ompBinaryPath: fakeSleep.exe, timeoutMs: 250, env: { PATH: process.env.PATH },
    })).rejects.toMatchObject({ code: 'TIMEOUT', reasonCode: 'import_claude_timeout' });
    const childPid = Number(fs.readFileSync(fakeSleep.pidFile, 'utf8'));
    await new Promise((r) => setTimeout(r, 60));
    let alive = true;
    try { process.kill(childPid, 0); } catch { alive = false; }
    expect(alive).toBe(false);

    // Missing output session path in stdout
    const fakeMiss = makeFakeOmp(d, 'missing_out');
    await expect(importClaudeToOmp({ sourceJsonlPath: makeClaudeJsonl(d), targetCwd: work, ompBinaryPath: fakeMiss.exe, env: { PATH: process.env.PATH } }))
      .rejects.toMatchObject({ code: 'INFRA_ERROR', reasonCode: 'import_output_missing_session_file' });
  });
});

describe('foreign-import Codex/Agy fallback and retire-policy', () => {
  it('Codex and Agy sources return use_portable_capsule and NEVER spawn omp (--from-codex/--from-agy never started)', async () => {
    const d = makeTmpDir();
    const work = path.join(d, 'work');
    fs.mkdirSync(work);
    const fake = makeFakeOmp(d, 'ok');

    for (const harness of ['codex', 'agy', 'antigravity']) {
      const res = await importForeignSession({
        sourceHarness: harness,
        sourceJsonlPath: path.join(d, `${harness}.jsonl`),
        targetCwd: work,
        ompBinaryPath: fake.exe, // if implementation tried to spawn omp it would write callsFile
        env: { PATH: process.env.PATH },
      });
      expect(res.ok).toBe(false);
      expect(res.action).toBe('use_portable_capsule');
      expect(res.fallback).toBe('use_portable_capsule');
      expect(res.spawnedProcess).toBe(false);
    }
    expect(fs.existsSync(fake.callsFile)).toBe(false); // zero process invocations for Codex/Agy!
  });

  it('shouldRetireNativeBinding triggers on boundary crossing or compaction ordinal > lastRunOrdinal', () => {
    expect(shouldRetireNativeBinding({
      binding: { lastRunOrdinal: 10, lastDeliveredEventSeq: 20 },
      currentContextBoundarySeq: 25,
      compactionEvents: [],
    })).toBe(true);

    expect(shouldRetireNativeBinding({
      binding: { lastRunOrdinal: 10, lastDeliveredEventSeq: 20 },
      currentContextBoundarySeq: 15,
      compactionEvents: [{ ordinal: 11 }],
    })).toBe(true);

    expect(shouldRetireNativeBinding({
      binding: { lastRunOrdinal: 15, lastDeliveredEventSeq: 30 },
      currentContextBoundarySeq: 25,
      compactionEvents: [{ ordinal: 10 }],
    })).toBe(false);

    expect(shouldRetireNativeBinding({ binding: { status: 'retired', lastRunOrdinal: 1 } })).toBe(true);

    const retiredStrategy = selectContextStrategy({
      binding: { lastRunOrdinal: 10 },
      compactionEvents: [{ ordinal: 12 }],
    });
    expect(retiredStrategy.strategy).toBe('fresh_from_capsule');

    // All 6 canonical strategy names present and wired
    expect(SUPPORTED_CONTEXT_STRATEGIES).toEqual([
      'native_continue', 'native_resume_or_load', 'native_fork', 'foreign_import_to_omp', 'structured_capsule_delta', 'fresh_from_capsule',
    ]);
    expect(selectContextStrategy({ isSameBinding: true }).strategy).toBe('native_continue');
    expect(selectContextStrategy({ isSameHarness: true, sameRunner: true, nativePersistenceAvailable: true }).strategy).toBe('native_resume_or_load');
    expect(selectContextStrategy({ forkRequested: true, nativeForkAvailable: true }).strategy).toBe('native_fork');
    expect(selectContextStrategy({ explicitForeignImport: true, sourceHarness: 'claude', foreignImportSupported: true }).strategy).toBe('foreign_import_to_omp');
    expect(selectContextStrategy({}).strategy).toBe('structured_capsule_delta');
  });
});
