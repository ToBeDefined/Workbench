import type { IdGen } from '@wb/contracts/ids';

/**
 * Deterministic sequential IdGen for tests: `next('task')` -> `task_000001`, `task_000002`, ...
 */
export function createDeterministicIdGen(initialCounter = 0): IdGen & { reset(): void; count(): number } {
  let counter = initialCounter;
  return {
    next(prefix: string): string {
      if (typeof prefix !== 'string' || prefix.length === 0) throw new Error('IdGen prefix must be non-empty');
      counter += 1;
      return `${prefix}_${String(counter).padStart(6, '0')}`;
    },
    reset() {
      counter = initialCounter;
    },
    count() {
      return counter;
    },
  };
}

/** Mulberry32 deterministic PRNG returning floats in [0, 1). Same seed -> identical sequence. */
export function createSeededRandom(seed: number): () => number {
  let a = seed >>> 0;
  return () => {
    a = (a + 0x6d2b79f5) >>> 0;
    let t = Math.imul(a ^ (a >>> 15), 1 | a);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

/** Deterministic UUID-shaped hex string from a monotonic seed number (v4 version/variant bits set). */
export function uuidFromSeed(n: number): string {
  const hex = (n >>> 0).toString(16).padStart(8, '0');
  const tail = ((n * 2654435761) >>> 0).toString(16).padStart(8, '0');
  return `${hex}-0000-4000-8000-${tail.padStart(12, '0')}`.slice(0, 36);
}

export function createSeededUuidGen(seed = 1): (prefix?: string) => string {
  let i = seed >>> 0;
  return (prefix?: string) => {
    i = (i + 1) >>> 0;
    const u = uuidFromSeed(i);
    return prefix ? `${prefix}_${u}` : u;
  };
}
