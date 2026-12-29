import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { CapabilityManifestSchema } from '@wb/contracts/capability';
import { clientSchemePack, createClientSchemePack } from '../src/pack.js';
import {
  runOpenSchemeOnSimulator,
  runSchemeBuild,
  runSchemeSearch,
  type ClientSchemePackConfig,
} from '../src/tools.js';

const TMP_PREFIX = 'wb-dom1-test-';
const tmpDirs: string[] = [];

afterEach(() => {
  while (tmpDirs.length) {
    const d = tmpDirs.pop()!;
    if (fs.existsSync(d)) {
      const real = fs.realpathSync(d);
      if (real.startsWith(fs.realpathSync(os.tmpdir()) + path.sep) && path.basename(real).startsWith(TMP_PREFIX)) {
        fs.rmSync(real, { recursive: true, force: true });
      }
    }
  }
});

function makeDataset(opts: { fetchedAt?: string } = {}): string {
  const d = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), TMP_PREFIX)));
  tmpDirs.push(d);
  fs.writeFileSync(path.join(d, 'META.json'), JSON.stringify({ fetched_at: opts.fetchedAt ?? new Date().toISOString(), count: 3 }));
  const items = [
    { id: 1, name: '沪深港通', link: 'futunn://quote/hStockConnect', business: '基础行情', status_label: '已上线', arg_names: [], arg_text: '' },
    { id: 7, name: '设置页', link: 'futunn://setting/main', business: '设置', status_label: '已上线', arg_names: ['tab'], arg_text: 'tab 设置标签' },
    { id: 950, name: 'AI应用问答', link: 'futunn://ai/chat?questionSC=', business: 'AI', status_label: '已上线', arg_names: ['questionSC'], arg_text: 'questionSC 问题 hex' },
  ];
  fs.writeFileSync(path.join(d, 'schemes-index.json'), JSON.stringify({ meta: {}, items }));
  fs.writeFileSync(
    path.join(d, 'schemes-details.json'),
    JSON.stringify({
      meta: {},
      items: [
        { id: 1, name: '沪深港通', link: 'futunn://quote/hStockConnect', recipe: { template: 'futunn://quote/hStockConnect', args: [], query_keys: [] } },
        {
          id: 7,
          name: '设置页',
          link: 'futunn://setting/main',
          recipe: {
            template: 'futunn://setting/main?tab=',
            query_keys: [{ key: 'tab', example: 'general' }],
            args: [{ name: 'tab', placement: 'query', required: false, description: '标签名' }],
          },
        },
        {
          id: 950,
          name: 'AI应用问答',
          link: 'futunn://ai/chat?questionSC=',
          recipe: {
            template: 'futunn://ai/chat?questionSC=',
            query_keys: [{ key: 'questionSC', example: '' }],
            args: [{ name: 'questionSC', placement: 'query', required: true, description: '问题 (hex)', isHex: true }],
          },
        },
      ],
    }),
  );
  return d;
}

function makeFakeBaguetteScript(dir: string): { scriptPath: string; logPath: string } {
  const scriptPath = path.join(dir, 'fake-baguette.sh');
  const logPath = path.join(dir, 'baguette-calls.jsonl');
  const content = [
    '#!/bin/sh',
    `printf '%s\\n' "$@" >> "${logPath}"`,
    'printf -- "---\\n" >> "' + logPath + '"',
    'if [ "$1" = "openurl" ]; then',
    '  echo "opened ok"',
    '  exit 0',
    'fi',
    'if [ "$1" = "describe-ui" ]; then',
    '  echo \'{"screen":{"title":"SettingsPage"},"actions":["tap:General"]}\'',
    '  exit 0',
    'fi',
    'exit 0',
    '',
  ].join('\n');
  fs.writeFileSync(scriptPath, content, { mode: 0o755 });
  fs.chmodSync(scriptPath, 0o755);
  return { scriptPath, logPath };
}

describe('M4-DOM-01 client-scheme pack', () => {
  it('exports a schema-valid CapabilityPack manifest, registers 3 namespaced tools, and unregisters cleanly', () => {
    const manifest = CapabilityManifestSchema.parse(clientSchemePack.manifest);
    expect(manifest.id).toBe('client-scheme');
    expect(manifest.mcpTools?.map((t) => t.name).sort()).toEqual(['open_scheme_on_simulator', 'scheme_build', 'scheme_search']);
    expect(manifest.mcpTools?.find((t) => t.name === 'open_scheme_on_simulator')?.riskClass).toBe('medium');
    expect(manifest.mcpTools?.find((t) => t.name === 'scheme_search')?.riskClass).toBe('low');
    expect(clientSchemePack.toolNamespaces).toEqual(['scheme_', 'open_scheme_']);

    const registered: Array<{ name: string; handler?: (a: unknown, c?: unknown) => unknown }> = [];
    const ctx = {
      config: () => ({}),
      registerTools: (tools: typeof registered) => {
        registered.push(...tools);
      },
      logger: { info: () => {}, warn: () => {}, error: () => {} },
      scopedStorage: { get: () => undefined, set: () => {}, delete: () => {} },
      jobs: {},
      events: { subscribe: () => () => {} },
    };
    clientSchemePack.activate(ctx as never);
    expect(registered).toHaveLength(3);
    expect(registered.map((t) => t.name).sort()).toEqual(['open_scheme_on_simulator', 'scheme_build', 'scheme_search']);
    clientSchemePack.deactivate();
  });

  it('scheme_search returns accurate candidates and fetched_at staleness warning on stale fixture', async () => {
    const dataset = makeDataset({ fetchedAt: '2020-01-01T00:00:00Z' });
    const res = runSchemeSearch({ datasetPath: dataset }, { query: '打开设置页', limit: 5 });
    expect(res.ok).toBe(true);
    const candidates = res.candidates as Array<{ id: number; name: string }>;
    expect(candidates[0].id).toBe(7);
    expect(res.datasetStale).toBe(true);
    expect(String(res.warning)).toContain('fetched_at');
    expect((res.warnings as string[]).length).toBeGreaterThan(0);

    const freshDataset = makeDataset({ fetchedAt: new Date().toISOString() });
    const fresh = runSchemeSearch({ datasetPath: freshDataset }, { query: 'AI问答' });
    expect(fresh.datasetStale).toBe(false);
    expect(fresh.warning).toBeUndefined();
    expect((fresh.candidates as Array<{ id: number }>)[0].id).toBe(950);

    const viaPack = createClientSchemePack();
    const handlers = new Map<string, (a: unknown, c?: unknown) => Promise<Record<string, unknown>>>();
    viaPack.activate({
      config: () => ({ datasetPath: freshDataset }),
      registerTools: (tools: Array<{ name: string; handler: (a: unknown, c?: unknown) => Promise<Record<string, unknown>> }>) => {
        for (const t of tools) handlers.set(t.name, t.handler);
      },
    } as never);
    const fromPack = await handlers.get('scheme_search')!({ query: '设置' });
    expect(fromPack.ok).toBe(true);
    expect((fromPack.candidates as Array<{ id: number }>)[0].id).toBe(7);
  });

  it('scheme_build builds encoded URL, handles required/isHex params, and never opens anything', () => {
    const dataset = makeDataset();
    const built = runSchemeBuild({ datasetPath: dataset }, { schemeId: 950, params: { questionSC: '巴菲特老了吗' } });
    expect(built.ok).toBe(true);
    expect(built.missingRequired).toEqual([]);
    expect(built.url).toBe(`futunn://ai/chat?questionSC=${Buffer.from('巴菲特老了吗', 'utf8').toString('hex')}`);

    const missing = runSchemeBuild({ datasetPath: dataset }, { schemeId: '950', params: {} });
    expect(missing.missingRequired).toEqual(['questionSC']);
    expect(missing.url).toBe('futunn://ai/chat');

    const simple = runSchemeBuild({ datasetPath: dataset }, { schemeId: 7, params: { tab: 'general & push' } });
    expect(simple.url).toBe('futunn://setting/main?tab=general%20%26%20push');
  });

  it('gracefully reports dataset not configured without throwing', () => {
    const s = runSchemeSearch({}, { query: '设置' });
    expect(s.ok).toBe(false);
    expect(s.code).toBe('DATASET_NOT_CONFIGURED');
    const b = runSchemeBuild({}, { schemeId: 1 });
    expect(b.ok).toBe(false);
    expect(b.code).toBe('DATASET_NOT_CONFIGURED');
  });

  it('rejects tel:, facetime, mailto and payment/trade or blacklisted schemes without invoking baguette', async () => {
    const runBaguette = vi.fn(async () => ({ exitCode: 0, stdout: '{}', stderr: '' }));
    const lease = { udid: 'SIM-UDID-1', leaseId: 'lease-1', taskId: 'task-1', status: 'active' };
    const config: ClientSchemePackConfig = { baguetteBin: '/nonexistent/baguette-should-not-run', blockedSchemes: ['evilblacklist'] };

    for (const url of [
      'tel://10086',
      'tel:10086',
      'facetime://user@example.com',
      'sms:10086',
      'mailto:foo@bar.com',
      'alipay://platformapi/startapp',
      'pay://checkout',
      'trade://placeOrder',
      'evilblacklist://open',
      'futunn://quote/price?token=supersecret&x=%zz',
    ]) {
      const res = await runOpenSchemeOnSimulator(config, { url, leaseBinding: lease }, { runBaguette });
      expect(res.ok, url).toBe(false);
      if (url.includes('%zz')) {
        expect(res.code).toBe('INVALID_URL_ENCODING');
      } else {
        expect(res.code, url).toBe('POLICY_DENIED');
      }
    }
    expect(runBaguette).not.toHaveBeenCalled();
  });

  it('rejects missing or invalid simulator leaseBinding without invoking baguette', async () => {
    const runBaguette = vi.fn(async () => ({ exitCode: 0, stdout: '{}', stderr: '' }));
    const url = 'futunn://quote/hStockConnect';
    for (const leaseBinding of [undefined, null, {}, { udid: '' }, { udid: 'U1', status: 'released' }, { udid: 'U1', expiresAt: 100 }]) {
      const res = await runOpenSchemeOnSimulator({}, { url, leaseBinding }, { runBaguette, nowMs: () => 1000 });
      expect(res.ok).toBe(false);
      expect(String(res.code)).toMatch(/LEASE/);
    }
    expect(runBaguette).not.toHaveBeenCalled();
  });

  it('opens on leased simulator via argv (no shell), redacts token query in logs/result, and auto-runs describe-ui', async () => {
    const dir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), TMP_PREFIX)));
    tmpDirs.push(dir);
    const fake = makeFakeBaguetteScript(dir);
    const logSpy = { info: vi.fn(), warn: vi.fn() };

    const res = await runOpenSchemeOnSimulator(
      { baguetteBin: fake.scriptPath },
      { url: 'futunn://quote/hStockConnect?token=mySecretToken&tab=1', leaseBinding: { nativeId: 'SIM-LEASE-9', leaseId: 'L-9', taskId: 'T-9' } },
      { logger: logSpy },
    );
    expect(res.ok).toBe(true);
    expect(res.opened).toBe(true);
    expect(res.udid).toBe('SIM-LEASE-9');
    expect(res.describeUiTriggered).toBe(true);
    expect(String(res.uiSummary)).toContain('SettingsPage');
    expect(String(res.url)).not.toContain('mySecretToken');
    expect(JSON.stringify(logSpy.info.mock.calls)).not.toContain('mySecretToken');

    const logLines = fs.readFileSync(fake.logPath, 'utf8');
    expect(logLines).toContain('openurl\n--udid\nSIM-LEASE-9\n');
    expect(logLines).toContain('describe-ui\n--udid\nSIM-LEASE-9\n--short');
  });
});
