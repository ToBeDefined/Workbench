// Manual real-model Core runner used ONLY by live-acceptance.mjs when WB_RUN_LIVE_MODEL_TESTS=1.
// Uses default createM1Services real OmpRpcDriver / AcpV1Driver (no fake drivers), per-session maxCostUsd enforced from config.
import path from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const HERE = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(HERE, '..', '..');
const { startDaemon } = await import(pathToFileURL(path.join(REPO_ROOT, 'apps/workbenchd/src/composition.ts')).href);

const maxCostUsd = Number(process.env.WB_LIVE_MAX_COST_USD || '1');
if (!Number.isFinite(maxCostUsd) || maxCostUsd <= 0 || maxCostUsd > 5) {
  process.stderr.write(`[live-core] invalid maxCostUsd=${maxCostUsd} (hard ceiling $5)\n`);
  process.exit(2);
}

const home = process.env.WORKBENCH_HOME;
const repoDir = process.env.WB_LIVE_REPO;
const targetDriver = process.env.WB_LIVE_TARGET_DRIVER || 'omp-rpc';
const ompBin = process.env.WB_OMP_BINARY;

const rt = await startDaemon({
  workbenchHome: home,
  ...(ompBin ? { ompBinaryPath: ompBin } : {}),
});

try {
  const opened = await rt.sessionService.openOrAttach({
    cwd: repoDir,
    driverKind: targetDriver,
    mode: 'managed',
  });
  await rt.sessionService.prompt({
    threadId: opened.threadId,
    text: 'In this repository, fix sum.js add(a, b) to return a + b. Keep changes minimal and run `node --test` to verify it passes. Budget is strictly capped.',
  });
  await rt.sessionService.waitForSettled({ threadId: opened.threadId, timeoutMs: 180_000 });
  await rt.sessionService.close({ threadId: opened.threadId, park: false });
  process.stderr.write(JSON.stringify({ ok: true, threadId: opened.threadId, maxCostUsd }) + '\n');
  await rt.stop({ graceMs: 5_000 });
  process.exit(0);
} catch (err) {
  try { await rt.stop({ graceMs: 2_000 }); } catch {}
  process.stderr.write(`[live-core] FAILED: ${err instanceof Error ? err.message : String(err)}\n`);
  process.exit(1);
}
