export const MAX_OUTLINE_BYTES_DEFAULT = 12 * 1024;

const ZERO_WIDTH_CODES = new Set([
  0x200b, 0x200c, 0x200d, 0xfeff, 0x2060, 0x00ad,
]);

export function normalizeLabel(s: string): string {
  if (s === null || s === undefined) return '';
  const str = String(s);
  let cleaned = '';
  for (let i = 0; i < str.length; i++) {
    const code = str.charCodeAt(i);
    if (ZERO_WIDTH_CODES.has(code)) continue;
    if (code === 10 || code === 13 || code === 9) {
      cleaned += ' ';
      continue;
    }
    if (code < 32 || code === 127) continue;
    cleaned += str[i];
  }
  return cleaned.replace(/\s+/g, ' ').trim();
}

export interface FrameRect {
  x: number;
  y: number;
  width: number;
  height: number;
}

export interface ScreenPoints {
  width: number;
  height: number;
}

export function pointsFromFrame(
  frameOrOpts: FrameRect | { frame: FrameRect; screen: ScreenPoints },
  screenArg?: ScreenPoints,
): { x: number; y: number } {
  const frame = 'frame' in frameOrOpts ? frameOrOpts.frame : frameOrOpts;
  const screen = 'frame' in frameOrOpts ? frameOrOpts.screen : screenArg;
  if (!screen || !(screen.width > 0) || !(screen.height > 0)) {
    throw new Error('pointsFromFrame requires screen.width and screen.height in device points (>0)');
  }
  // Coordinates from describe-ui frames are already in device points: never divide pixels or apply scale ratios.
  const cx = frame.x + frame.width / 2;
  const cy = frame.y + frame.height / 2;
  const clamp = (v: number, hi: number) => Math.max(0, Math.min(hi, v));
  return {
    x: Number(clamp(cx, screen.width).toFixed(2)),
    y: Number(clamp(cy, screen.height).toFixed(2)),
  };
}

export const frameCenterPoints = pointsFromFrame;

export function compressRepeatedWhitespace(text: string): string {
  return String(text ?? '')
    .replace(/\r\n/g, '\n')
    .replace(/[ \t]+\n/g, '\n')
    .replace(/\n{3,}/g, '\n\n');
}

export function truncateUtf8ToBytes(text: string, maxBytes: number): string {
  const buf = Buffer.from(String(text ?? ''), 'utf8');
  if (buf.length <= maxBytes) return buf.toString('utf8');
  const out = buf.subarray(0, maxBytes).toString('utf8');
  return out.endsWith('\uFFFD') ? out.slice(0, -1) : out;
}

export interface NormalizeOutlineResult {
  text: string;
  truncated: boolean;
  byteLength: number;
}

export function normalizeOutline(text: string, opts: { maxBytes?: number } = {}): NormalizeOutlineResult {
  const maxBytes = Math.max(64, Math.floor(opts.maxBytes ?? MAX_OUTLINE_BYTES_DEFAULT));
  const cleanedLines = compressRepeatedWhitespace(String(text ?? ''))
    .split('\n')
    .map((line) => normalizeLabelKeepStructure(line))
    .join('\n')
    .trim();

  if (Buffer.byteLength(cleanedLines, 'utf8') <= maxBytes) {
    return { text: cleanedLines, truncated: false, byteLength: Buffer.byteLength(cleanedLines, 'utf8') };
  }

  const marker = '\n...[outline truncated]';
  const budget = Math.max(0, maxBytes - Buffer.byteLength(marker, 'utf8'));
  let body = truncateUtf8ToBytes(cleanedLines, budget);
  while (Buffer.byteLength(body + marker, 'utf8') > maxBytes && body.length > 0) {
    body = body.slice(0, Math.floor(body.length * 0.95));
  }
  const finalText = body + marker;
  return { text: finalText, truncated: true, byteLength: Buffer.byteLength(finalText, 'utf8') };
}

function normalizeLabelKeepStructure(line: string): string {
  let out = '';
  for (let i = 0; i < line.length; i++) {
    const code = line.charCodeAt(i);
    if (ZERO_WIDTH_CODES.has(code)) continue;
    if (code < 32 && code !== 9) continue;
    if (code === 127) continue;
    out += line[i];
  }
  return out.replace(/[ \t]{2,}/g, ' ').trimEnd();
}

export function truncateFailureText(text: string, maxBytes = 8192): string {
  return truncateUtf8ToBytes(String(text ?? ''), Math.max(0, maxBytes));
}
