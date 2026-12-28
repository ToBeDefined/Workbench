import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import crypto from 'node:crypto';

export interface TempSweepTarget {
  dir: string;
  extensions?: string[];
  olderThanMs?: number;
  label?: string;
}

export interface SweepResult {
  removedFiles: number;
  removedBytes: number;
  skippedActive: number;
  skippedDirs: string[];
}

export class TempSweepRegistry {
  private readonly targets = new Map<string, TempSweepTarget>();

  register(target: TempSweepTarget): () => void {
    const absDir = path.resolve(target.dir);
    const key = `${absDir}\0${target.label ?? 'default'}`;
    this.targets.set(key, { ...target, dir: absDir });
    return () => {
      this.targets.delete(key);
    };
  }

  entries(): TempSweepTarget[] {
    return [...this.targets.values()];
  }

  sweep(opts: { olderThanMs: number; now?: number; isActivePath?: (absPath: string) => boolean }): SweepResult {
    const now = opts.now ?? Date.now();
    let removedFiles = 0;
    let removedBytes = 0;
    let skippedActive = 0;
    const skippedDirs: string[] = [];

    for (const t of this.targets.values()) {
      if (!fs.existsSync(t.dir)) continue;
      let realDir: string;
      try {
        realDir = fs.realpathSync.native(t.dir);
      } catch {
        skippedDirs.push(t.dir);
        continue;
      }

      // Boundary safety: never sweep filesystem root or home directory itself
      if (realDir === path.parse(realDir).root || realDir === os.homedir()) {
        skippedDirs.push(realDir);
        continue;
      }

      const ttl = t.olderThanMs ?? opts.olderThanMs;
      const exts = t.extensions && t.extensions.length > 0 ? t.extensions : ['.tmp'];

      for (const name of fs.readdirSync(realDir)) {
        if (!exts.some((ext) => name.endsWith(ext))) continue;
        const fileAbs = path.join(realDir, name);
        // Containment double check (direct child of realDir)
        if (path.dirname(fileAbs) !== realDir) continue;
        if (opts.isActivePath && opts.isActivePath(fileAbs)) {
          skippedActive++;
          continue;
        }
        try {
          const st = fs.lstatSync(fileAbs);
          if (!st.isFile()) continue;
          if (now - st.mtimeMs <= ttl) continue;
          fs.unlinkSync(fileAbs);
          removedFiles++;
          removedBytes += st.size;
        } catch {
          // Concurrent disappearance is harmless
        }
      }
    }

    return { removedFiles, removedBytes, skippedActive, skippedDirs };
  }
}

export class JobSpoolWriter {
  readonly fd: number;
  private readonly hash = crypto.createHash('sha256');
  bytes = 0;

  constructor(readonly filePath: string) {
    fs.mkdirSync(path.dirname(filePath), { recursive: true, mode: 0o700 });
    this.fd = fs.openSync(filePath, 'w', 0o600);
  }

  write(chunk: Buffer | string): void {
    const buf = Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk, 'utf8');
    this.hash.update(buf);
    fs.writeSync(this.fd, buf);
    this.bytes += buf.length;
  }

  close(): { bytes: number; sha256: string } {
    fs.closeSync(this.fd);
    return { bytes: this.bytes, sha256: this.hash.digest('hex') };
  }
}
