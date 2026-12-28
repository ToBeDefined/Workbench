import type { z } from 'zod';

export function stringifyJson(value: unknown): string {
  if (value === undefined) {
    throw new Error('stringifyJson cannot encode top-level undefined');
  }
  const seen = new WeakSet<object>();
  const encoded = JSON.stringify(value, (_key, val: unknown) => {
    if (typeof val === 'bigint') return Number(val);
    if (typeof val === 'object' && val !== null) {
      if (seen.has(val)) throw new Error('stringifyJson cannot encode circular structure');
      seen.add(val);
    }
    return val;
  });
  if (encoded === undefined) throw new Error('stringifyJson produced undefined');
  return encoded;
}

export function parseJson<T = unknown>(text: string, schema?: z.ZodType<T>): T {
  let raw: unknown;
  try {
    raw = JSON.parse(text);
  } catch (err) {
    throw new Error(`Corrupt JSON column: ${err instanceof Error ? err.message : String(err)}`);
  }
  if (schema) return schema.parse(raw);
  return raw as T;
}
