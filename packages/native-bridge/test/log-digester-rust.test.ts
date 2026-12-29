import { describe, it, expect, beforeAll, afterAll, afterEach } from 'vitest';
import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import {
  digestFileViaRust,
  digestTextViaRust,
  normalizeLineViaRust,
  toCoreLogDigest,
  closeLogDigestPool,
} from '../src/log-digester-rust.js';
import { digestText as tsDigestText, normalizeLogLineForSignature as tsNormalize } from '../src/log-digester-ts.js';
import { LogDigestSchema } from '../src/types.js';

let sidecarBin = '';
const tmpDirs: string[] = [];

function makeTmpDir(): string {
  const d = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-logdig-test-'));
  const real = fs.realpathSync(d);
  expect(real.startsWith(fs.realpathSync(os.tmpdir()) + path.sep)).toBe(true);
  tmpDirs.push(real);
  return real;
}

beforeAll(() => {
  const targetDir = path.resolve('.workbench-local/native-target');
  const cargoBin = path.join(os.homedir(), '.cargo', 'bin');
  const res = spawnSync('cargo', ['build', '--manifest-path', path.resolve('native/Cargo.toml'), '-p', 'wb-log-digest', '--bin', 'wb-log-digest-sidecar'], {
    encoding: 'utf8',
    env: {
      ...process.env,
      CARGO_TARGET_DIR: targetDir,
      PATH: `${cargoBin}${path.delimiter}${process.env.PATH ?? ''}`,
    },
  });
  if (res.status !== 0) throw new Error(`cargo build wb-log-digest failed:\n${res.stderr}`);
  sidecarBin = path.join(targetDir, 'debug', 'wb-log-digest-sidecar');
  expect(fs.existsSync(sidecarBin)).toBe(true);
}, 120_000);

afterAll(async () => {
  await closeLogDigestPool();
});

afterEach(() => {
  while (tmpDirs.length > 0) {
    const d = tmpDirs.pop()!;
    if (!fs.existsSync(d)) continue;
    const real = fs.realpathSync(d);
    expect(real.startsWith(fs.realpathSync(os.tmpdir()) + path.sep)).toBe(true);
    expect(path.basename(real).startsWith('wb-logdig-test-')).toBe(true);
    fs.rmSync(real, { recursive: true, force: true });
  }
});

describe('Rust log-digest semantic alignment with log-digester-ts', () => {
  it('produces identical signatureHash and matching core diagnostics/failures for representative build/test logs', async () => {
    const samples = [
      [
        'Compiling App...',
        '/Users/alice/project/Sources/App/Main.swift:42:9: error TS1234: cannot convert value of type String',
        'note: candidate exists',
        '/Users/alice/project/Sources/App/Other.swift:15:2: warning: unused variable bar',
        'FAIL AppTests.testStartup: expected 1 got 2',
        'AssertionError: expected true to be false',
        'tail build line 1',
        'tail build line 2',
      ].join('\n'),
      [
        'e: file:///home/build/work/src/Main.kt: (12, 3): unresolved reference: foo',
        'w: file:///home/build/work/src/Other.kt: (7, 1): parameter never used',
        'Error: Gradle task failed unexpectedly',
        'FAIL: org.junit.TestCase#run: AssertionError [ERR_ASSERTION]: values differ',
        'done',
      ].join('\n'),
      // Clean log without errors/failures exercises T| tail fallback signature path.
      ['step 1 download dependencies', 'step 2 compile success', 'step 3 archive complete', 'BUILD SUCCEEDED'].join('\n'),
    ];

    for (const text of samples) {
      const ts = tsDigestText(text);
      const rust = await digestTextViaRust(sidecarBin, text);
      expect(rust.signatureHash).toBe(ts.signatureHash);
      const core = toCoreLogDigest(rust);
      LogDigestSchema.parse(core);
      expect(core.signatureHash).toBe(ts.signatureHash);
      expect(core.diagnostics).toEqual(ts.diagnostics);
      expect(core.failures).toEqual(ts.failures);
    }
  });

  it('normalization rules match TS byte-for-byte across timestamps, temp paths, UUIDs, hex and line numbers', async () => {
    const lines = [
      '2026-12-28T10:15:30.123Z /private/var/folders/xy/abc123/T/Foo.swift:12:3: error: Boom 0xdeadbeef',
      '/var/folders/aa/bb/T/file.log:999:88: warning: test',
      '/tmp/wb-12345/work/App.ts: (12, 5): error message',
      'file:///Users/tbd/Git/Proj/file.ts:12:5 error: error at line 44',
      '/home/builder/work/src/x.cpp:100:2: error: uuid 123e4567-e89b-12d3-a456-426614174000 addr 0x7fff5fbff8c0 hex 0123456789abcdef0123',
      '12:34:56 message line 12   extra   spaces',
      '2026-01-02 03:04:05Z normal text without file',
    ];
    // Fuzz more combinations deterministically.
    const more: string[] = [];
    for (let i = 0; i < 300; i++) {
      more.push(`${lines[i % lines.length]} extra-${i % 7} 0x${(i * 997).toString(16).padEnd(5, '0')} line ${i}`);
    }
    const all = [...lines, ...more];
    const rustNorms = await Promise.all(all.map((l) => normalizeLineViaRust(sidecarBin, l)));
    for (let i = 0; i < all.length; i++) {
      expect(rustNorms[i], `line mismatch at ${i}`).toBe(tsNormalize(all[i]));
    }
  });

  it('signatureHash stays stable when line numbers, timestamps and temp roots change (matches TS stability)', async () => {
    const logA = [
      '2026-12-28T09:00:00Z build start',
      '/var/folders/11/aa/T/src/Foo.swift:12:3: error: missing symbol FooBar',
      'FAIL UnitTests.testFoo: mismatch',
    ].join('\n');
    const logB = [
      '2027-03-04T21:11:22Z build start',
      '/private/var/folders/99/zz/T/src/Foo.swift:987:77: error: missing symbol FooBar',
      'FAIL UnitTests.testFoo: mismatch',
    ].join('\n');

    const tsA = tsDigestText(logA);
    const tsB = tsDigestText(logB);
    const rA = await digestTextViaRust(sidecarBin, logA);
    const rB = await digestTextViaRust(sidecarBin, logB);
    expect(rA.signatureHash).toBe(rB.signatureHash);
    expect(rA.signatureHash).toBe(tsA.signatureHash);
    expect(rB.signatureHash).toBe(tsB.signatureHash);
  });
});

describe('Rust log-digest streaming and cascade aggregation', () => {
  it('1 root import error + 500 cascade errors aggregates into one root group with count 501 and keeps ±5 context lines', async () => {
    const dir = makeTmpDir();
    const file = path.join(dir, 'cascade.log');
    const lines: string[] = [];
    for (let i = 1; i <= 6; i++) lines.push(`pre-context line ${i}`);
    lines.push('/repo/Sources/Foo.swift:1:1: error: no such module WidgetKit');
    for (let i = 1; i <= 500; i++) {
      lines.push(`/repo/Sources/Mod${i}.swift:${i * 10}:4: error: no such module WidgetKit`);
    }
    fs.writeFileSync(file, lines.join('\n') + '\n', 'utf8');

    // Pass file path only (no large base64/string in JSON IPC).
    const r = await digestFileViaRust(sidecarBin, file, { timeoutMs: 20_000 });
    expect(r.errorCount).toBe(501);
    expect(r.rootCauses).toHaveLength(1);
    expect(r.rootCauses[0].count).toBe(501);
    expect(r.rootCauses.length).toBe(1);
    expect(r.diagnostics.length).toBeLessThanOrEqual(100);
    expect(r.firstErrorContext.before.length).toBe(5);
    expect(r.firstErrorContext.before[0]).toBe('pre-context line 2');
    expect(r.firstErrorContext.line).toContain('no such module WidgetKit');
    expect(r.firstErrorContext.after.length).toBe(5);
    expect(r.firstErrorContext.after[0]).toContain('Mod1.swift');
  });

  it('streams a >50MB log file from disk by path without base64/inline transfer and supports maxBytes tail window', async () => {
    const dir = makeTmpDir();
    const file = path.join(dir, 'huge.log');
    const fd = fs.openSync(file, 'w');
    const filler = '2026-12-28T10:00:00Z info build normal progress line abcdefghijklmnopqrstuvwxyz 0123456789\n';
    let expectedErrors = 0;
    let written = 0;
    let idx = 0;
    const target = 52 * 1024 * 1024;
    while (written < target) {
      let chunk = '';
      for (let k = 0; k < 500; k++) {
        const n = idx++;
        if (n % 2500 === 0) {
          expectedErrors++;
          chunk += `/build/Sources/F.swift:${n + 1}:1: error E${String(1000 + (n % 8000)).slice(1)}: synthetic error ${n}\n`;
        } else {
          chunk += filler;
        }
      }
      const buf = Buffer.from(chunk, 'utf8');
      fs.writeSync(fd, buf);
      written += buf.length;
    }
    fs.closeSync(fd);

    const statSize = fs.statSync(file).size;
    expect(statSize).toBeGreaterThan(50 * 1024 * 1024);

    const t0 = performance.now();
    const r = await digestFileViaRust(sidecarBin, file, { timeoutMs: 30_000 });
    const elapsedMs = performance.now() - t0;
    expect(r.bytesRead).toBe(statSize);
    expect(r.errorCount).toBe(expectedErrors);
    expect(r.ioError == null).toBe(true);
    expect(r.diagnostics.length).toBeLessThanOrEqual(100);
    console.log(`sidecar 50MB file streaming digest: ${(statSize / 1048576).toFixed(1)}MB in ${elapsedMs.toFixed(1)}ms`);

    const tailWin = await digestFileViaRust(sidecarBin, file, { maxBytes: 1024 * 1024, timeoutMs: 10_000 });
    expect(tailWin.bytesRead).toBeLessThanOrEqual(1024 * 1024 + 1024);
    expect(tailWin.bytesRead).toBeLessThan(statSize);
    expect(tailWin.errorCount).toBeGreaterThan(0);

    fs.rmSync(file, { force: true });
  }, 60_000);
});
