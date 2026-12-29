import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import crypto from 'node:crypto';
import { EXIT_CODES, asBooleanFlag, type FlagSpec, type ParsedArgs, type WbCommand, type CommandRunContext } from '../cli-kit.js';

const flags: Record<string, FlagSpec> = {
  out: { type: 'string', description: 'Output directory for rendered service files', placeholder: '<dir>' },
  platform: { type: 'string', description: 'Target platform: darwin | linux (defaults to current platform)', placeholder: 'darwin|linux' },
  control: { type: 'string', description: 'Control plane URL (wss://...)', placeholder: '<url>' },
  'invite-file': { type: 'string', description: 'Path to one-shot runner invite token file (read once and removed)', placeholder: '<path>' },
  dir: { type: 'string', description: 'Runner local state directory to inspect', placeholder: '<dir>' },
  'state-dir': { type: 'string', description: 'Runner state directory for keys/enroll metadata', placeholder: '<dir>' },
  'device-name': { type: 'string', description: 'Device name label for runner keypair', placeholder: '<name>' },
  json: { type: 'boolean', description: 'Emit JSON result on stdout' },
};

const HELP = [
  'Usage: wb runner <subcommand> [flags]',
  '',
  'Subcommands:',
  '  wb runner render-service --out <dir> [--platform darwin|linux] [--json]',
  '  wb runner status [--dir <stateDir>] [--json]',
  '  wb runner enroll --control <wss-url> --invite-file <path> [--state-dir <dir>] [--json]',
].join('\n');

function str(args: ParsedArgs, key: string): string | undefined {
  const v = args.flags[key];
  return typeof v === 'string' && v.length > 0 ? v : undefined;
}

function emit(ctx: CommandRunContext, data: Record<string, unknown>, human?: string): number {
  if (ctx.json || asBooleanFlag(ctx.env.WB_JSON_OUTPUT)) {
    ctx.writeJson(data);
  } else {
    ctx.writeHuman(human ?? JSON.stringify(data, null, 2));
  }
  return data.ok === false ? EXIT_CODES.BUSINESS : EXIT_CODES.OK;
}

function usageFail(ctx: CommandRunContext, message: string): number {
  if (ctx.json) {
    ctx.writeJson({ ok: false, error: { code: 'USAGE', message }, help: HELP });
  } else {
    ctx.writeHuman(`error: ${message}\n${HELP}`);
  }
  return EXIT_CODES.USAGE;
}

function escXml(s: string): string {
  return s.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/"/g, '&quot;');
}

function renderLocalServiceFiles(platform: string, outDir: string): string[] {
  fs.mkdirSync(outDir, { recursive: true, mode: 0o700 });
  const label = 'so.workbench.runner';
  const binPath = path.resolve('apps/workbench-runner/dist/main.js');
  if (platform === 'darwin') {
    const plist = [
      '<?xml version="1.0" encoding="UTF-8"?>',
      '<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">',
      '<plist version="1.0">',
      '<dict>',
      `  <key>Label</key><string>${escXml(label)}</string>`,
      '  <key>ProgramArguments</key>',
      '  <array>',
      `    <string>${escXml(process.execPath)}</string>`,
      `    <string>${escXml(binPath)}</string>`,
      '  </array>',
      '  <key>RunAtLoad</key><true/>',
      '</dict>',
      '</plist>',
      '',
    ].join('\n');
    const p = path.join(outDir, `${label}.plist`);
    fs.writeFileSync(p, plist, { mode: 0o644 });
    return [p];
  }
  const unit = [
    '[Unit]',
    'Description=Workbench Remote Runner',
    '',
    '[Service]',
    'Type=simple',
    `ExecStart=${process.execPath} ${binPath}`,
    'Restart=on-failure',
    'RestartSec=5',
    'KillSignal=SIGTERM',
    'TimeoutStopSec=45',
    '',
    '[Install]',
    'WantedBy=default.target',
    '',
  ].join('\n');
  const p = path.join(outDir, `${label}.service`);
  fs.writeFileSync(p, unit, { mode: 0o644 });
  return [p];
}

export const command: WbCommand = {
  name: 'runner',
  summary: 'Remote runner lifecycle: render-service, status and local enroll key bootstrap',
  flags,
  examples: [
    'wb runner render-service --out /tmp/wb-runner-service --platform darwin --json',
    'wb runner status --json',
    'wb runner enroll --control wss://control.example/runner --invite-file /tmp/invite.token --json',
  ],
  async run(args: ParsedArgs, ctx: CommandRunContext): Promise<number> {
    const sub = args.positionals[0] ?? 'help';

    if (sub === 'help' || sub === '--help') {
      if (ctx.json) ctx.writeJson({ ok: true, help: HELP });
      else ctx.writeHuman(HELP);
      return EXIT_CODES.OK;
    }

    if (sub === 'render-service') {
      const outDirRaw = str(args, 'out') ?? args.positionals[1];
      if (!outDirRaw) return usageFail(ctx, 'render-service requires --out <dir>');
      const platform = str(args, 'platform') ?? process.platform;
      if (platform !== 'darwin' && platform !== 'linux') return usageFail(ctx, `unsupported platform: ${platform}`);
      const outDir = path.resolve(outDirRaw);
      const files = renderLocalServiceFiles(platform, outDir);
      return emit(ctx, { ok: true, platform, outDir, files, applied: false });
    }

    if (sub === 'status') {
      const stateDir = path.resolve(str(args, 'dir') ?? str(args, 'state-dir') ?? ctx.env.WB_RUNNER_STATE_DIR ?? path.join(os.homedir(), '.workbench-runner'));
      const auditPath = path.join(stateDir, 'audit.jsonl');
      let lastAudit: unknown = null;
      try {
        if (fs.existsSync(auditPath)) {
          const lines = fs.readFileSync(auditPath, 'utf8').trim().split('\n').filter(Boolean);
          if (lines.length > 0) lastAudit = JSON.parse(lines[lines.length - 1]);
        }
      } catch {
        lastAudit = null;
      }

      let remote: unknown = null;
      if (args.flags['remote'] !== false && typeof ctx.client?.request === 'function') {
        try {
          remote = await ctx.client.request('remote.runner.list', {}, { timeoutMs: 2000 });
        } catch {
          remote = null;
        }
      }

      return emit(ctx, {
        ok: true,
        stateDir,
        exists: fs.existsSync(stateDir),
        draining: lastAudit && typeof lastAudit === 'object' ? (lastAudit as { event?: string }).event === 'drain_start' : false,
        lastAudit,
        remote,
      });
    }

    if (sub === 'enroll') {
      const invitePath = str(args, 'invite-file');
      if (!invitePath) return usageFail(ctx, 'enroll requires --invite-file <path> (never pass token directly on argv)');
      const absInvite = path.resolve(invitePath);
      if (!fs.existsSync(absInvite)) return usageFail(ctx, `invite file not found: ${absInvite}`);

      const token = fs.readFileSync(absInvite, 'utf8').trim();
      if (!token) return usageFail(ctx, 'invite file is empty');
      fs.rmSync(absInvite, { force: true });

      const stateDir = path.resolve(str(args, 'state-dir') ?? ctx.env.WB_RUNNER_STATE_DIR ?? path.join(os.homedir(), '.workbench-runner'));
      fs.mkdirSync(stateDir, { recursive: true, mode: 0o700 });
      fs.chmodSync(stateDir, 0o700);
      const keysDir = path.join(stateDir, 'keys');
      fs.mkdirSync(keysDir, { recursive: true, mode: 0o700 });

      const deviceName = str(args, 'device-name') ?? 'wb-runner';
      const privateKeyPath = path.join(keysDir, `${deviceName}.key.pem`);
      const publicKeyPath = path.join(keysDir, `${deviceName}.pub.pem`);

      let publicKeyPem: string;
      let fingerprint: string;
      if (fs.existsSync(privateKeyPath)) {
        fs.chmodSync(privateKeyPath, 0o600);
        const priv = crypto.createPrivateKey({ key: fs.readFileSync(privateKeyPath, 'utf8'), format: 'pem' });
        const pub = crypto.createPublicKey(priv);
        publicKeyPem = pub.export({ type: 'spki', format: 'pem' }).toString();
        fingerprint = crypto.createHash('sha256').update(pub.export({ type: 'spki', format: 'der' })).digest('hex');
      } else {
        const { privateKey, publicKey } = crypto.generateKeyPairSync('ed25519');
        const privPem = privateKey.export({ type: 'pkcs8', format: 'pem' }).toString();
        publicKeyPem = publicKey.export({ type: 'spki', format: 'pem' }).toString();
        fs.writeFileSync(privateKeyPath, privPem, { mode: 0o600 });
        fs.chmodSync(privateKeyPath, 0o600);
        fingerprint = crypto.createHash('sha256').update(publicKey.export({ type: 'spki', format: 'der' })).digest('hex');
      }
      fs.writeFileSync(publicKeyPath, publicKeyPem, { mode: 0o644 });

      const controlUrl = str(args, 'control') ?? null;
      const enrollMeta = {
        controlUrl,
        fingerprint,
        tokenSha256: crypto.createHash('sha256').update(token).digest('hex'),
        preparedAt: Date.now(),
      };
      fs.writeFileSync(path.join(stateDir, 'pending-enroll.json'), JSON.stringify(enrollMeta, null, 2) + '\n', { mode: 0o600 });

      return emit(ctx, {
        ok: true,
        deviceName,
        stateDir,
        publicKeyPath,
        privateKeyPath,
        fingerprint,
        controlUrl,
        inviteConsumed: true,
        privateKeyExportedInOutput: false,
      });
    }

    return usageFail(ctx, `unknown runner subcommand: ${sub}`);
  },
};

export default command;
