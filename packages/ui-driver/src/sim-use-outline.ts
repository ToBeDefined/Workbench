import crypto from 'node:crypto';
import { UiObservationSchema } from '@wb/contracts/devices';
import type { UiObservation, UiAffordance } from '@wb/contracts/devices';
import { normalizeLabel, normalizeOutline } from './normalize.js';

export interface SimUseOutlineEntry {
  alias: string;
  label: string;
  role?: string | undefined;
  value?: string | undefined;
  frame?: { x: number; y: number; width: number; height: number } | undefined;
  line?: string | undefined;
}

export interface SimUseParsedOutline {
  entries: SimUseOutlineEntry[];
  screenPoints?: { width: number; height: number } | undefined;
  wholeNewScreen: boolean;
  crashDetected: boolean;
  crashBanner?: string | undefined;
  rawText: string;
}

const CRASH_BANNER_RE = /PROCESS DISAPPEARED|CRASH DIALOG DETECTED/;
const WHOLE_NEW_SCREEN_RE = /\bwhole new screen\b/i;

export function detectCrashBanner(text: string): string | null {
  const m = CRASH_BANNER_RE.exec(text);
  if (!m) return null;
  const lines = text.split(/\r?\n/);
  const idx = lines.findIndex((l) => CRASH_BANNER_RE.test(l));
  const sliceLines = lines.slice(Math.max(0, idx), Math.min(lines.length, idx + 6));
  return sliceLines.join('\n').slice(0, 1000);
}

export function hasWholeNewScreenSignal(text: string): boolean {
  return WHOLE_NEW_SCREEN_RE.test(text);
}

function frameFromObj(f: unknown): { x: number; y: number; width: number; height: number } | undefined {
  if (!f || typeof f !== 'object') return undefined;
  const r = f as Record<string, unknown>;
  if (typeof r.x === 'number' && typeof r.y === 'number' && typeof r.width === 'number' && typeof r.height === 'number') {
    return { x: r.x, y: r.y, width: r.width, height: r.height };
  }
  if (typeof r.left === 'number' && typeof r.top === 'number' && typeof r.right === 'number' && typeof r.bottom === 'number') {
    return { x: r.left, y: r.top, width: r.right - r.left, height: r.bottom - r.top };
  }
  return undefined;
}

export function parseSimUseOutline(input: string): SimUseParsedOutline {
  const text = String(input ?? '');
  const entries: SimUseOutlineEntry[] = [];
  let screenPoints: { width: number; height: number } | undefined;
  const seenAlias = new Set<string>();

  for (const rawLine of text.split(/\r?\n/)) {
    const line = rawLine.trimEnd();
    const screenM = /(?:App|Screen)\s*:\s*.*?\s+(\d+)\s*x\s*(\d+)/i.exec(line) ?? /(\d+)\s*[x×]\s*(\d+)\s*(?:pt|points)/i.exec(line);
    if (screenM && !screenPoints) {
      const w = Number(screenM[1]);
      const h = Number(screenM[2]);
      if (w > 0 && h > 0) screenPoints = { width: w, height: h };
    }

    const aliasM = /@(\d+)\b/.exec(line);
    if (!aliasM) continue;
    const alias = '@' + aliasM[1];
    if (seenAlias.has(alias)) continue;
    seenAlias.add(alias);

    let label = '';
    const qm = /"([^"]+)"|'([^']+)'/.exec(line);
    if (qm) label = qm[1] ?? qm[2] ?? '';
    else {
      // Strip prefix up to alias and role token in brackets or plain token.
      const after = line.slice((aliasM.index ?? 0) + alias.length).trim();
      const bracket = /^\[([^\]]+)\]\s*(.*)$/.exec(after);
      if (bracket) label = bracket[2].trim();
      else label = after.replace(/\([^)]*\)\s*$/, '').replace(/=\s*\S+\s*$/, '').trim();
    }

    let role: string | undefined;
    const rm = /\b(Button|Switch|Cell|StaticText|TextField|TextView|Text|Image|CheckBox|Checkbox|Slider|Link|Toggle|EditText|AXButton|AXSwitch)\b/.exec(line);
    if (rm) role = rm[1];

    let frame: { x: number; y: number; width: number; height: number } | undefined;
    const fm = /\((\d+(?:\.\d+)?),\s*(\d+(?:\.\d+)?),\s*(\d+(?:\.\d+)?),\s*(\d+(?:\.\d+)?)\)/.exec(line);
    if (fm) {
      frame = { x: Number(fm[1]), y: Number(fm[2]), width: Number(fm[3]), height: Number(fm[4]) };
    }

    const valM = /\bvalue\s*[=:]\s*(\S+)/i.exec(line);
    const value = valM ? valM[1] : undefined;
    entries.push({
      alias,
      label: normalizeLabel(label) || alias,
      ...(role !== undefined ? { role } : {}),
      ...(value !== undefined ? { value } : {}),
      ...(frame !== undefined ? { frame } : {}),
      line: line.trim(),
    });
  }

  const crashBanner = detectCrashBanner(text);
  return {
    entries,
    ...(screenPoints !== undefined ? { screenPoints } : {}),
    wholeNewScreen: hasWholeNewScreenSignal(text),
    crashDetected: Boolean(crashBanner),
    ...(crashBanner ? { crashBanner } : {}),
    rawText: text,
  };
}

export function parseSimUseJsonOutline(input: string | Record<string, unknown>): SimUseParsedOutline {
  const rawText = typeof input === 'string' ? input : JSON.stringify(input);
  const crashBanner = detectCrashBanner(rawText);
  const obj: Record<string, unknown> = typeof input === 'string' ? (JSON.parse(input) as Record<string, unknown>) : input;
  const data: Record<string, unknown> = obj && typeof obj.data === 'object' && obj.data !== null ? (obj.data as Record<string, unknown>) : obj;

  const arrRaw = Array.isArray(data.elements) ? data.elements : Array.isArray(data.affordances) ? data.affordances : Array.isArray(data.items) ? data.items : Array.isArray(data.nodes) ? data.nodes : [];
  const entries: SimUseOutlineEntry[] = [];
  arrRaw.slice(0, 500).forEach((item, idx) => {
    if (!item || typeof item !== 'object') return;
    const r = item as Record<string, unknown>;
    const aliasRaw = typeof r.alias === 'string' ? r.alias : typeof r.ref === 'string' ? r.ref : '';
    const alias = aliasRaw.startsWith('@') ? aliasRaw : '@' + String(typeof r.index === 'number' ? r.index : idx + 1).replace(/^@/, '');
    const label = normalizeLabel(String(r.label ?? r.name ?? r.text ?? (Array.isArray(r.names) ? r.names[0] ?? '' : '') ?? ''));
    const role = typeof r.role === 'string' ? r.role : typeof r.type === 'string' ? r.type : undefined;
    const value = r.value !== undefined && r.value !== null ? String(r.value) : undefined;
    const frame = frameFromObj(r.frame ?? r.rect ?? r.bounds);
    entries.push({
      alias,
      label: label || alias,
      ...(role !== undefined ? { role } : {}),
      ...(value !== undefined ? { value } : {}),
      ...(frame !== undefined ? { frame } : {}),
    });
  });

  const scr = data.screen && typeof data.screen === 'object' ? (data.screen as Record<string, unknown>) : null;
  const screenPoints = scr && typeof scr.width === 'number' && typeof scr.height === 'number' && scr.width > 0 && scr.height > 0 ? { width: scr.width, height: scr.height } : undefined;
  const combinedText = rawText + '\n' + entries.map((e) => `${e.alias} ${e.label} ${e.value ?? ''}`).join('\n');
  return {
    entries,
    ...(screenPoints !== undefined ? { screenPoints } : {}),
    wholeNewScreen: hasWholeNewScreenSignal(combinedText),
    crashDetected: Boolean(crashBanner),
    ...(crashBanner ? { crashBanner } : {}),
    rawText,
  };
}

export function parseSimUseOutputToOutline(stdout: string): SimUseParsedOutline {
  const trimmed = String(stdout ?? '').trim();
  if (trimmed.startsWith('{') || trimmed.startsWith('[')) {
    try {
      const parsed = JSON.parse(trimmed) as unknown;
      if (parsed && typeof parsed === 'object' && !Array.isArray(parsed)) return parseSimUseJsonOutline(parsed as Record<string, unknown>);
    } catch {
      // Fall through to text parser.
    }
  }
  return parseSimUseOutline(String(stdout ?? ''));
}

export function buildSimUseObservation(parsed: SimUseParsedOutline, generationToken: string, maxOutlineBytes = 12 * 1024): UiObservation {
  const affordances: UiAffordance[] = parsed.entries.slice(0, 150).map((e) => ({
    label: e.label,
    ref: e.alias,
    ...(e.role !== undefined ? { role: e.role } : {}),
    ...(e.value !== undefined ? { value: e.value } : {}),
    ...(e.frame !== undefined ? { frame: e.frame } : {}),
  }));

  const lines: string[] = [];
  if (parsed.crashDetected && parsed.crashBanner) lines.push(parsed.crashBanner);
  for (const e of parsed.entries) lines.push(`${e.alias} ${e.label}${e.role ? ' (' + e.role + ')' : ''}${e.value !== undefined ? ' = ' + e.value : ''}`);
  if (parsed.entries.length === 0) lines.push(parsed.rawText.slice(0, 2000));

  const norm = normalizeOutline(lines.join('\n'), { maxBytes: maxOutlineBytes });
  return UiObservationSchema.parse({
    outline: norm.text,
    affordances,
    ...(parsed.screenPoints ? { screenPoints: parsed.screenPoints } : {}),
    changeInfo: {
      wholeNewScreen: parsed.wholeNewScreen,
      generation: Number.parseInt(generationToken.replace(/\D/g, ''), 10) || 0,
    },
    outlineToken: generationToken,
    truncated: norm.truncated || parsed.entries.length > 150,
    capturedAt: Date.now(),
  });
}

export function shaOutlineToken(text: string): string {
  return crypto.createHash('sha256').update(text).digest('hex').slice(0, 24);
}
