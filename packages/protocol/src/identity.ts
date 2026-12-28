import crypto from 'node:crypto';
import type { KeyObject } from 'node:crypto';

export interface DeviceKeyPair {
  publicKeySpki: string;
  fingerprint: string;
}

export interface GeneratedDeviceKeyPair extends DeviceKeyPair {
  readonly privateKey: KeyObject;
  readonly publicKey: KeyObject;
}

export function fingerprintFromSpkiDer(spkiDer: Uint8Array): string {
  return crypto.createHash('sha256').update(spkiDer).digest('hex').slice(0, 32);
}

export function publicKeyToSpkiDer(key: KeyObject | string): Buffer {
  const pub: KeyObject = typeof key === 'string' ? crypto.createPublicKey(key) : key.type === 'private' ? crypto.createPublicKey(key) : key;
  return pub.export({ format: 'der', type: 'spki' });
}

export function publicKeyFromSpki(spki: string): KeyObject {
  if (typeof spki !== 'string' || spki.length === 0) throw new Error('publicKeySpki must be non-empty');
  if (spki.includes('BEGIN PUBLIC KEY')) {
    return crypto.createPublicKey({ key: spki, format: 'pem' });
  }
  return crypto.createPublicKey({ key: Buffer.from(spki, 'base64'), format: 'der', type: 'spki' });
}

export function spkiDerFromBase64OrPem(spki: string): Buffer {
  return publicKeyFromSpki(spki).export({ format: 'der', type: 'spki' });
}

export function fingerprintOfPublicKey(key: KeyObject | string): string {
  return fingerprintFromSpkiDer(publicKeyToSpkiDer(key));
}

export function exportPublicKeyJwk(key: KeyObject | string): Record<string, unknown> {
  const pub = typeof key === 'string' ? publicKeyFromSpki(key) : crypto.createPublicKey(key);
  return pub.export({ format: 'jwk' }) as unknown as Record<string, unknown>;
}

export function attachKeyObjects<T extends DeviceKeyPair>(dto: T, privateKey: KeyObject, publicKey: KeyObject): T & { readonly privateKey: KeyObject; readonly publicKey: KeyObject } {
  Object.defineProperties(dto, {
    privateKey: { value: privateKey, enumerable: false, writable: false, configurable: false },
    publicKey: { value: publicKey, enumerable: false, writable: false, configurable: false },
  });
  return dto as T & { readonly privateKey: KeyObject; readonly publicKey: KeyObject };
}

export function generateDeviceKeyPair(): GeneratedDeviceKeyPair {
  const { privateKey, publicKey } = crypto.generateKeyPairSync('ed25519');
  const spkiDer = publicKey.export({ format: 'der', type: 'spki' });
  const dto: DeviceKeyPair = {
    publicKeySpki: spkiDer.toString('base64'),
    fingerprint: fingerprintFromSpkiDer(spkiDer),
  };
  return attachKeyObjects(dto, privateKey, publicKey);
}

export function loadDeviceKeyPairFromPrivateKey(privateKey: KeyObject): GeneratedDeviceKeyPair {
  const publicKey = crypto.createPublicKey(privateKey);
  const spkiDer = publicKey.export({ format: 'der', type: 'spki' });
  const dto: DeviceKeyPair = {
    publicKeySpki: spkiDer.toString('base64'),
    fingerprint: fingerprintFromSpkiDer(spkiDer),
  };
  return attachKeyObjects(dto, privateKey, publicKey);
}
