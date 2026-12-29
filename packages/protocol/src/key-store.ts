import fs from 'node:fs';
import path from 'node:path';
import crypto from 'node:crypto';
import type { KeyObject } from 'node:crypto';
import { attachKeyObjects, fingerprintFromSpkiDer, publicKeyToSpkiDer } from './identity.js';
import type { DeviceKeyPair } from './identity.js';

export interface KeyStoreBackend {
  load(deviceName: string): Promise<string | KeyObject | null> | string | KeyObject | null;
  save?(deviceName: string, privateKeyPkcs8Pem: string): Promise<void> | void;
  delete?(deviceName: string): Promise<void> | void;
}

export interface StoredDeviceKey extends DeviceKeyPair {
  readonly privateKey: KeyObject;
  readonly publicKey: KeyObject;
  readonly privateKeyPath: string;
  readonly publicKeyPath: string;
}

export interface LoadOrCreateKeyOptions {
  onWarn?: (message: string) => void;
  backend?: KeyStoreBackend;
}

const DEVICE_NAME_RE = /^[A-Za-z0-9][A-Za-z0-9._-]{0,127}$/;

function assertDeviceName(deviceName: string): void {
  if (typeof deviceName !== 'string' || !DEVICE_NAME_RE.test(deviceName) || deviceName.includes('..')) {
    throw new Error(`Invalid deviceName for key store: ${JSON.stringify(deviceName)}`);
  }
}

export function deviceKeyPaths(storeDir: string, deviceName: string): { dir: string; privateKeyPath: string; publicKeyPath: string } {
  assertDeviceName(deviceName);
  return {
    dir: path.resolve(storeDir),
    privateKeyPath: path.resolve(storeDir, `${deviceName}.key.pem`),
    publicKeyPath: path.resolve(storeDir, `${deviceName}.pub.pem`),
  };
}

function tightenDirPermissions(dir: string, onWarn?: (msg: string) => void): void {
  fs.mkdirSync(dir, { recursive: true, mode: 0o700 });
  const mode = fs.statSync(dir).mode & 0o777;
  if (mode !== 0o700) {
    fs.chmodSync(dir, 0o700);
    const msg = `Tightened key directory permissions to 0700: ${dir}`;
    onWarn?.(msg);
    process.emitWarning(msg, { code: 'WB_KEY_DIR_PERMISSION' });
  }
}

function writeFileAtomicFsync(target: string, content: string, mode: number): void {
  const dir = path.dirname(target);
  const tmp = path.join(dir, `.tmp-${process.pid}-${crypto.randomBytes(8).toString('hex')}`);
  let fd: number | undefined;
  try {
    fd = fs.openSync(tmp, 'wx', mode);
    fs.writeSync(fd, content, null, 'utf8');
    fs.fsyncSync(fd);
    fs.closeSync(fd);
    fd = undefined;
    fs.chmodSync(tmp, mode);
    fs.renameSync(tmp, target);
    try {
      const dfd = fs.openSync(dir, 'r');
      try { fs.fsyncSync(dfd); } finally { fs.closeSync(dfd); }
    } catch {
      // directory fsync is best-effort across filesystems
    }
  } catch (err) {
    if (fd !== undefined) {
      try { fs.closeSync(fd); } catch { /* ignore */ }
    }
    try { fs.rmSync(tmp, { force: true }); } catch { /* ignore */ }
    throw err;
  }
}

export function loadOrCreateDeviceKey(storeDir: string, deviceName: string, opts: LoadOrCreateKeyOptions = {}): StoredDeviceKey {
  const { dir, privateKeyPath, publicKeyPath } = deviceKeyPaths(storeDir, deviceName);
  tightenDirPermissions(dir, opts.onWarn);

  if (fs.existsSync(privateKeyPath)) {
    const privMode = fs.statSync(privateKeyPath).mode & 0o777;
    if ((privMode & 0o077) !== 0) {
      fs.chmodSync(privateKeyPath, 0o600);
      const msg = `Tightened private key file permissions from ${privMode.toString(8)} to 0600: ${privateKeyPath}`;
      opts.onWarn?.(msg);
      process.emitWarning(msg, { code: 'WB_KEY_FILE_PERMISSION' });
    } else if (privMode !== 0o600) {
      fs.chmodSync(privateKeyPath, 0o600);
    }
    const pem = fs.readFileSync(privateKeyPath, 'utf8');
    const privateKey = crypto.createPrivateKey({ key: pem, format: 'pem' });
    const derivedPublic = crypto.createPublicKey(privateKey);
    const derivedSpki = derivedPublic.export({ format: 'der', type: 'spki' });

    if (fs.existsSync(publicKeyPath)) {
      const pubPem = fs.readFileSync(publicKeyPath, 'utf8');
      const loadedPub = crypto.createPublicKey({ key: pubPem, format: 'pem' });
      const loadedSpki = loadedPub.export({ format: 'der', type: 'spki' });
      if (!loadedSpki.equals(derivedSpki)) {
        throw new Error(`Keypair mismatch for device '${deviceName}': public key does not match private key`);
      }
    } else {
      writeFileAtomicFsync(publicKeyPath, derivedPublic.export({ type: 'spki', format: 'pem' }).toString(), 0o644);
    }
    fs.chmodSync(publicKeyPath, 0o644);

    const dto: DeviceKeyPair = {
      publicKeySpki: derivedSpki.toString('base64'),
      fingerprint: fingerprintFromSpkiDer(derivedSpki),
    };
    const attached = attachKeyObjects(dto, privateKey, derivedPublic);
    Object.defineProperties(attached, {
      privateKeyPath: { value: privateKeyPath, enumerable: true },
      publicKeyPath: { value: publicKeyPath, enumerable: true },
    });
    return attached as StoredDeviceKey;
  }

  const { privateKey, publicKey } = crypto.generateKeyPairSync('ed25519');
  const privPem = privateKey.export({ type: 'pkcs8', format: 'pem' }).toString();
  const pubPem = publicKey.export({ type: 'spki', format: 'pem' }).toString();
  writeFileAtomicFsync(privateKeyPath, privPem, 0o600);
  writeFileAtomicFsync(publicKeyPath, pubPem, 0o644);

  const spkiDer = Buffer.from(publicKeyToSpkiDer(publicKey));
  const dto: DeviceKeyPair = {
    publicKeySpki: spkiDer.toString('base64'),
    fingerprint: fingerprintFromSpkiDer(spkiDer),
  };
  const attached = attachKeyObjects(dto, privateKey, publicKey);
  Object.defineProperties(attached, {
    privateKeyPath: { value: privateKeyPath, enumerable: true },
    publicKeyPath: { value: publicKeyPath, enumerable: true },
  });
  return attached as StoredDeviceKey;
}

export function publicSpkiMatchesKey(spkiBase64OrPem: string, key: KeyObject | string): boolean {
  const a = spkiBase64OrPem.includes('BEGIN PUBLIC KEY')
    ? publicKeyToSpkiDer(spkiBase64OrPem)
    : Buffer.from(spkiBase64OrPem, 'base64');
  const b = publicKeyToSpkiDer(key);
  return a.length === b.length && crypto.timingSafeEqual(a, b);
}
