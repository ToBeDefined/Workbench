export interface ByteRange {
  start: number;
  end: number;
}

export type RangeInput = ByteRange | { offset: number; length: number };

export function toByteRange(input: RangeInput): ByteRange {
  if ('start' in input) return { start: Number(input.start), end: Number(input.end) };
  const start = Number(input.offset);
  return { start, end: start + Number(input.length) };
}

export function mergeIntervals(inputs: ReadonlyArray<RangeInput>): ByteRange[] {
  const normalized = inputs
    .map(toByteRange)
    .filter((r) => Number.isFinite(r.start) && Number.isFinite(r.end) && r.start >= 0 && r.end > r.start)
    .map((r) => ({ start: Math.floor(r.start), end: Math.floor(r.end) }))
    .sort((a, b) => (a.start !== b.start ? a.start - b.start : a.end - b.end));

  const merged: ByteRange[] = [];
  for (const cur of normalized) {
    const last = merged[merged.length - 1];
    if (last && cur.start <= last.end) {
      if (cur.end > last.end) last.end = cur.end;
    } else {
      merged.push({ ...cur });
    }
  }
  return merged;
}

export function subtractIntervals(coveredInputs: ReadonlyArray<RangeInput>, totalSizeBytes?: number): ByteRange[] {
  const covered = mergeIntervals(coveredInputs);
  if (totalSizeBytes !== undefined) {
    const limit = Math.max(0, Math.floor(totalSizeBytes));
    if (limit === 0) return [];
    const missing: ByteRange[] = [];
    let cursor = 0;
    for (const r of covered) {
      if (r.start >= limit) break;
      const s = Math.max(0, r.start);
      const e = Math.min(limit, r.end);
      if (s > cursor) missing.push({ start: cursor, end: s });
      if (e > cursor) cursor = e;
    }
    if (cursor < limit) missing.push({ start: cursor, end: limit });
    return missing;
  }

  const missing: ByteRange[] = [];
  for (let i = 1; i < covered.length; i += 1) {
    if (covered[i].start > covered[i - 1].end) {
      missing.push({ start: covered[i - 1].end, end: covered[i].start });
    }
  }
  return missing;
}

export function isRangeFullyCovered(covered: ReadonlyArray<RangeInput>, offset: number, byteLength: number): boolean {
  if (byteLength <= 0) return true;
  const merged = mergeIntervals(covered);
  const targetEnd = offset + byteLength;
  for (const r of merged) {
    if (r.start <= offset && r.end >= targetEnd) return true;
    if (r.end <= offset) continue;
    if (r.start > offset) return false;
  }
  return false;
}

export class ArtifactChunkStore {
  private readonly byKey = new Map<string, ByteRange[]>();

  add(key: string, offset: number, byteLength: number): ByteRange[] {
    return this.addRange(key, { start: offset, end: offset + byteLength });
  }

  addRange(key: string, range: RangeInput): ByteRange[] {
    const existing = this.byKey.get(key) ?? [];
    const next = mergeIntervals([...existing, toByteRange(range)]);
    this.byKey.set(key, next);
    return next.map((r) => ({ ...r }));
  }

  ranges(key: string): ByteRange[] {
    return (this.byKey.get(key) ?? []).map((r) => ({ ...r }));
  }

  receivedRanges(key: string): ByteRange[] {
    return this.ranges(key);
  }

  missingRanges(key: string, totalSizeBytes?: number): ByteRange[] {
    return subtractIntervals(this.byKey.get(key) ?? [], totalSizeBytes);
  }

  receivedBytes(key: string): number {
    return (this.byKey.get(key) ?? []).reduce((acc, r) => acc + (r.end - r.start), 0);
  }

  hasRange(key: string, offset: number, byteLength: number): boolean {
    return isRangeFullyCovered(this.byKey.get(key) ?? [], offset, byteLength);
  }

  isComplete(key: string, totalBytes: number): boolean {
    if (totalBytes === 0) return true;
    if (totalBytes < 0) return false;
    const merged = this.byKey.get(key) ?? [];
    return merged.length === 1 && merged[0].start <= 0 && merged[0].end >= totalBytes;
  }

  clear(key: string): void {
    this.byKey.delete(key);
  }

  clearAll(): void {
    this.byKey.clear();
  }

  get size(): number {
    return this.byKey.size;
  }
}

export { ArtifactChunkStore as ChunkStore };
