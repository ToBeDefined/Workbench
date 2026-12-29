import crypto from 'node:crypto';
import { UiActionResultSchema, UiObservationSchema, defaultDeviceCapabilities } from '@wb/contracts/devices';
import type { UiAction, UiObservation, UiActionResult, UiAffordance } from '@wb/contracts/devices';
import { normalizeLabel, normalizeOutline, pointsFromFrame } from './normalize.js';
import { UiDriverError } from './types.js';

function isRecord(v: unknown): v is Record<string, unknown> {
  return typeof v === 'object' && v !== null && !Array.isArray(v);
}

export function isAsciiText(s: string): boolean {
  for (let i = 0; i < s.length; i++) {
    const c = s.charCodeAt(i);
    const ok = (c >= 32 && c <= 126) || c === 10 || c === 13 || c === 9;
    if (!ok) return false;
  }
  return s.length > 0;
}

export interface BaguetteMapContext {
  nativeId: string;
  screenPoints?: { width: number; height: number } | undefined;
  resolveArtifactPath?: ((artifactId: string) => string | undefined) | undefined;
}

export interface BaguetteCliPlan {
  transport: 'exec';
  argv: string[];
  verb: string;
  needsTextReadback: boolean;
  expect?: string | undefined;
  expectGone?: string | undefined;
}

export function appIdOf(action: { appId?: string | undefined; bundleId?: string | undefined; applicationId?: string | undefined }): string {
  const id = action.bundleId ?? action.appId ?? action.applicationId;
  if (!id || typeof id !== 'string') throw new UiDriverError('INVALID_ACTION_INPUT', 'bundleId/appId/applicationId is required for app action');
  if (!/^[A-Za-z0-9][A-Za-z0-9.-]{0,255}$/.test(id)) throw new UiDriverError('INVALID_ACTION_INPUT', `invalid bundle identifier: ${JSON.stringify(id)}`);
  return id;
}

export function buildBaguetteObserveArgv(nativeId: string, short = true): string[] {
  return ['baguette', 'describe-ui', '--udid', nativeId, ...(short ? ['--short'] : [])];
}

export function mapActionToBaguetteCli(action: UiAction, ctx: BaguetteMapContext): BaguetteCliPlan {
  const u = ctx.nativeId;
  if (!u) throw new UiDriverError('INVALID_LEASE', 'nativeId required to build baguette command');

  switch (action.kind) {
    case 'tap': {
      const label = action.label ?? action.ref;
      if (label) {
        const argv = ['baguette', 'tap', '--udid', u, '--label', label];
        if (action.mode === 'touch') argv.push('--touch');
        argv.push('--then-describe-ui');
        return { transport: 'exec', argv, verb: 'tap', needsTextReadback: false, expect: action.expect, expectGone: action.expectGone };
      }
      if (action.x !== undefined && action.y !== undefined) {
        const sp = ctx.screenPoints;
        if (!sp || !(sp.width > 0) || !(sp.height > 0)) {
          throw new UiDriverError('MISSING_SCREEN_POINTS', 'coordinate tap requires screen width/height in device points from describe-ui (refusing blind pixels)');
        }
        const pt = pointsFromFrame({ x: action.x - 0.5, y: action.y - 0.5, width: 1, height: 1 }, sp);
        return {
          transport: 'exec',
          argv: [
            'baguette', 'tap', '--udid', u,
            '--x', String(pt.x), '--y', String(pt.y),
            '--width', String(sp.width), '--height', String(sp.height),
            '--then-describe-ui',
          ],
          verb: 'tap',
          needsTextReadback: false,
          expect: action.expect,
          expectGone: action.expectGone,
        };
      }
      throw new UiDriverError('INVALID_ACTION_INPUT', 'tap requires label, ref or x+y');
    }

    case 'swipe': {
      const { startX, startY, endX, endY } = swipeCoords(action, ctx.screenPoints);
      const w = ctx.screenPoints?.width ?? 390;
      const h = ctx.screenPoints?.height ?? 844;
      const argv = [
        'baguette', 'swipe', '--udid', u,
        '--start-x', String(startX), '--start-y', String(startY),
        '--end-x', String(endX), '--end-y', String(endY),
        '--width', String(w), '--height', String(h),
      ];
      if (action.durationMs !== undefined) argv.push('--duration', String(action.durationMs / 1000));
      argv.push('--then-describe-ui');
      return { transport: 'exec', argv, verb: 'swipe', needsTextReadback: false };
    }

    case 'scroll': {
      const dir = action.direction;
      return mapActionToBaguetteCli({ kind: 'swipe', direction: dir }, ctx);
    }

    case 'type_text': {
      if (isAsciiText(action.text) && !action.label) {
        return { transport: 'exec', argv: ['baguette', 'type', '--udid', u, '--text', action.text], verb: 'type', needsTextReadback: true };
      }
      if (isAsciiText(action.text) && action.label) {
        return { transport: 'exec', argv: ['baguette', 'fill', '--udid', u, '--label', action.label, '--text', action.text], verb: 'fill', needsTextReadback: true };
      }
      return {
        transport: 'exec',
        argv: ['baguette', 'paste', '--udid', u, '--text', action.text],
        verb: 'paste',
        needsTextReadback: true,
      };
    }

    case 'press_button':
      return { transport: 'exec', argv: ['baguette', 'press', '--udid', u, '--button', action.button], verb: 'press', needsTextReadback: false };

    case 'launch_app': {
      const bundleId = appIdOf(action);
      return {
        transport: 'exec',
        argv: ['baguette', 'launch', '--udid', u, '--bundle-id', bundleId, '--relaunch', '--then-describe-ui'],
        verb: 'launch',
        needsTextReadback: false,
        expect: action.expectLabel,
      };
    }

    case 'terminate_app': {
      const bundleId = appIdOf(action);
      // baguette 0.6.0 has no terminate verb; use simulator terminate semantics (positional udid on simctl).
      return { transport: 'exec', argv: ['xcrun', 'simctl', 'terminate', u, bundleId], verb: 'terminate', needsTextReadback: false };
    }

    case 'install_app': {
      const p = action.artifactPath ?? (action.artifactId ? ctx.resolveArtifactPath?.(action.artifactId) : undefined);
      if (!p) throw new UiDriverError('INVALID_ACTION_INPUT', 'install_app requires artifactPath or resolvable artifactId');
      return { transport: 'exec', argv: ['baguette', 'install', '--udid', u, p], verb: 'install', needsTextReadback: false };
    }

    case 'wait':
      return { transport: 'exec', argv: buildBaguetteObserveArgv(u, true), verb: 'describe-ui', needsTextReadback: false };

    default:
      throw new UiDriverError('INVALID_ACTION_INPUT', `unsupported action kind`);
  }
}

export function swipeCoords(action: { direction?: 'up' | 'down' | 'left' | 'right' | undefined; startX?: number | undefined; startY?: number | undefined; endX?: number | undefined; endY?: number | undefined }, sp?: { width: number; height: number }): { startX: number; startY: number; endX: number; endY: number } {
  if (action.startX !== undefined && action.startY !== undefined && action.endX !== undefined && action.endY !== undefined) {
    return { startX: action.startX, startY: action.startY, endX: action.endX, endY: action.endY };
  }
  const w = sp?.width ?? 390;
  const h = sp?.height ?? 844;
  const cx = Math.round(w / 2);
  const cy = Math.round(h / 2);
  switch (action.direction ?? 'up') {
    case 'up': return { startX: cx, startY: Math.round(h * 0.75), endX: cx, endY: Math.round(h * 0.25) };
    case 'down': return { startX: cx, startY: Math.round(h * 0.25), endX: cx, endY: Math.round(h * 0.75) };
    case 'left': return { startX: Math.round(w * 0.75), startY: cy, endX: Math.round(w * 0.25), endY: cy };
    case 'right': return { startX: Math.round(w * 0.25), startY: cy, endX: Math.round(w * 0.75), endY: cy };
  }
}

export function mapActionToBaguetteWire(action: UiAction, ctx: BaguetteMapContext): Record<string, unknown> {
  if (action.kind === 'tap') {
    const label = action.label ?? action.ref;
    const env: Record<string, unknown> = { type: 'tap', then_describe_ui: true };
    if (label) {
      env.label = label;
      if (action.mode === 'touch') env.touch = true;
      return env;
    }
    if (action.x === undefined || action.y === undefined || !ctx.screenPoints) {
      throw new UiDriverError('MISSING_SCREEN_POINTS', 'coordinate wire tap requires x,y and screen width/height in device points');
    }
    env.x = action.x;
    env.y = action.y;
    env.width = ctx.screenPoints.width;
    env.height = ctx.screenPoints.height;
    if (action.mode === 'touch') env.touch = true;
    return env;
  }
  if (action.kind === 'type_text') {
    if (isAsciiText(action.text) && !action.label) return { type: 'type', text: action.text };
    if (isAsciiText(action.text) && action.label) return { type: 'fill', label: action.label, text: action.text, then_describe_ui: true };
    return { type: 'paste', text: action.text };
  }
  if (action.kind === 'swipe') {
    const { startX, startY, endX, endY } = swipeCoords(action, ctx.screenPoints);
    return {
      type: 'swipe',
      startX, startY, endX, endY,
      width: ctx.screenPoints?.width ?? 390,
      height: ctx.screenPoints?.height ?? 844,
      then_describe_ui: true,
    };
  }
  throw new UiDriverError('INVALID_ACTION_INPUT', `action kind ${action.kind} is not supported on baguette wire transport`);
}

function collectLabelsFromNode(node: unknown, out: string[], max: number): void {
  if (out.length >= max || !isRecord(node)) return;
  const lbl = typeof node.label === 'string' && node.label ? normalizeLabel(node.label) : '';
  if (lbl && !out.includes(lbl)) out.push(lbl);
  if (Array.isArray(node.children)) for (const c of node.children) collectLabelsFromNode(c, out, max);
}

export function extractVisibleNames(obj: Record<string, unknown>, max = 30): string[] {
  const out: string[] = [];
  const add = (v: unknown) => {
    if (typeof v !== 'string') return;
    const n = normalizeLabel(v);
    if (n && !out.includes(n) && out.length < max) out.push(n);
  };
  for (const key of ['visible', 'matches']) {
    const arr = obj[key];
    if (Array.isArray(arr)) {
      for (const item of arr) {
        if (typeof item === 'string') add(item);
        else if (isRecord(item)) add(typeof item.label === 'string' ? item.label : item.name);
      }
    }
  }
  const affs = Array.isArray(obj.affordances) ? obj.affordances : [];
  for (const a of affs) {
    if (!isRecord(a)) continue;
    add(a.label);
    if (Array.isArray(a.names)) for (const n of a.names) add(n);
  }
  if (Array.isArray(obj.text)) for (const t of obj.text) add(t);
  collectLabelsFromNode(obj.tree ?? obj.root, out, max);
  return out.slice(0, max);
}

function toAffordance(raw: Record<string, unknown>): UiAffordance | null {
  const names = Array.isArray(raw.names) ? raw.names.filter((x): x is string => typeof x === 'string').map(normalizeLabel) : undefined;
  const labelRaw = typeof raw.label === 'string' && raw.label ? raw.label : (names && names.length > 0 ? names[0] : typeof raw.title === 'string' ? raw.title : '');
  const label = normalizeLabel(labelRaw);
  if (!label) return null;
  const f = isRecord(raw.frame) && typeof raw.frame.x === 'number' && typeof raw.frame.y === 'number' && typeof raw.frame.width === 'number' && typeof raw.frame.height === 'number'
    ? { x: raw.frame.x, y: raw.frame.y, width: raw.frame.width, height: raw.frame.height }
    : undefined;
  const aff: UiAffordance = { label };
  if (names && names.length > 0) aff.names = names;
  if (typeof raw.role === 'string') aff.role = raw.role;
  else if (typeof raw.type === 'string') aff.role = raw.type;
  if (typeof raw.identifier === 'string') aff.ref = raw.identifier;
  else if (typeof raw.ref === 'string') aff.ref = raw.ref;
  if (typeof raw.disabled === 'boolean') aff.disabled = raw.disabled;
  if (raw.value !== undefined && raw.value !== null) aff.value = String(raw.value);
  if (f) aff.frame = f;
  return aff;
}

function collectTreeAffordances(node: unknown, out: UiAffordance[], max: number): void {
  if (out.length >= max || !isRecord(node)) return;
  const hasChildren = Array.isArray(node.children) && node.children.length > 0;
  const role = typeof node.role === 'string' ? node.role : '';
  const isActionable = role.includes('Button') || role.includes('Switch') || role.includes('Cell') || role.includes('Link') || role.includes('TextField') || role.includes('CheckBox') || role === 'AXSlider';
  if (isActionable || (!hasChildren && typeof node.label === 'string' && node.label)) {
    const aff = toAffordance(node);
    if (aff) out.push(aff);
  }
  if (Array.isArray(node.children)) for (const c of node.children) collectTreeAffordances(c, out, max);
}

export function parseBaguetteDescribeUi(input: string | Record<string, unknown>, opts: { maxOutlineBytes?: number } = {}): UiObservation {
  let obj: Record<string, unknown>;
  try {
    obj = typeof input === 'string' ? (JSON.parse(input) as Record<string, unknown>) : input;
  } catch (e) {
    throw new UiDriverError('DESCRIBE_UI_PARSE_FAILED', `baguette describe-ui output is not JSON: ${e instanceof Error ? e.message : String(e)}`);
  }
  if (!isRecord(obj)) throw new UiDriverError('DESCRIBE_UI_PARSE_FAILED', 'baguette describe-ui output is not a JSON object');
  const src = isRecord(obj.short) ? { ...obj, ...obj.short } : isRecord(obj.data) && (obj.data.affordances || obj.data.screen) ? { ...obj, ...obj.data } : obj;

  let affordances: UiAffordance[] = [];
  if (Array.isArray(src.affordances)) {
    for (const a of src.affordances) {
      if (!isRecord(a)) continue;
      const aff = toAffordance(a);
      if (aff && affordances.length < 500) affordances.push(aff);
    }
  } else {
    collectTreeAffordances(src.tree ?? src.root ?? src, affordances, 500);
  }

  const scr = isRecord(src.screen) && typeof src.screen.width === 'number' && typeof src.screen.height === 'number'
    ? { width: src.screen.width as number, height: src.screen.height as number }
    : undefined;

  const lines: string[] = [];
  if (scr) lines.push(`Screen ${scr.width}x${scr.height} points`);
  const affsCap = affordances.slice(0, 120);
  for (const a of affsCap) {
    const parts = [a.label];
    if (a.role) parts.push(`(${a.role})`);
    if (a.value !== undefined) parts.push(`= ${a.value}`);
    if (a.frame) parts.push(`@${a.frame.x},${a.frame.y} ${a.frame.width}x${a.frame.height}`);
    if (a.disabled) parts.push('[disabled]');
    lines.push(parts.join(' '));
  }
  if (Array.isArray(src.text)) {
    for (const t of src.text.slice(0, 100)) if (typeof t === 'string' && normalizeLabel(t)) lines.push(normalizeLabel(t));
  }
  if (isRecord(src.values)) {
    for (const [k, v] of Object.entries(src.values).slice(0, 80)) lines.push(`${normalizeLabel(k)}: ${normalizeLabel(String(v))}`);
  }
  if (lines.length === 0 && (src.role || src.label)) {
    const labels: string[] = [];
    collectLabelsFromNode(src, labels, 100);
    lines.push(...labels);
  }

  const normOpts: { maxBytes?: number } = {};
  if (opts.maxOutlineBytes !== undefined) normOpts.maxBytes = opts.maxOutlineBytes;
  const norm = normalizeOutline(lines.join('\n'), normOpts);
  return UiObservationSchema.parse({
    outline: norm.text,
    affordances: affsCap,
    ...(scr ? { screenPoints: scr } : {}),
    outlineToken: crypto.createHash('sha256').update(norm.text).digest('hex').slice(0, 24),
    truncated: norm.truncated || affordances.length > affsCap.length,
    capturedAt: Date.now(),
  });
}

export function mapBaguetteResultToActionResult(
  raw: unknown,
  opts: {
    action?: UiAction;
    verb?: string;
    usedFallback?: 'accessibility' | 'touch' | 'paste' | 'type';
    durationMs?: number;
    readbackConfirmed?: boolean;
    needReadback?: boolean;
  } = {},
): UiActionResult {
  const obj: Record<string, unknown> = isRecord(raw) ? raw : { ok: false, error: String(raw ?? 'non-object baguette reply') };
  const visibleNames = extractVisibleNames(obj, 25);

  const errText = typeof obj.error === 'string' ? obj.error : typeof obj.message === 'string' ? obj.message : '';
  const haystack = `${errText} ${JSON.stringify(obj.type ?? '')}`.toLowerCase();
  if (/crash|backboardd killed|process terminated unexpectedly/.test(haystack) && obj.ok === false) {
    return UiActionResultSchema.parse({
      verdict: 'crash_detected',
      ok: false,
      crashDetected: true,
      summary: slice(errText || 'crash signal in baguette response', 2000),
      ...(visibleNames.length ? { visibleNames } : {}),
    });
  }

  if (obj.ok === false || (errText && obj.changed === undefined && obj.affordances === undefined && obj.screen === undefined)) {
    const ambiguous = /ambiguous|multiple matches|more than one match/i.test(errText) || (Array.isArray(obj.matches) && obj.matches.length > 1);
    const isTimeout = /timeout|timed out|Failure\.timeout/i.test(errText);
    return UiActionResultSchema.parse({
      verdict: ambiguous ? 'sent_no_change' : isTimeout ? 'result_unknown' : 'sent_no_change',
      ok: false,
      changed: false,
      summary: slice(errText || 'baguette action failed without tap retry', 4000),
      hint: slice(ambiguous ? 'Label matched multiple controls; action was not retried. Re-observe and disambiguate.' : `Command not retried: ${errText}`, 1000),
      ...(visibleNames.length > 0 ? { visibleNames } : {}),
      crashDetected: false,
      ...(opts.durationMs !== undefined ? { durationMs: opts.durationMs } : {}),
    });
  }

  let verdict: UiActionResult['verdict'] = 'confirmed';
  let changed: boolean | undefined = typeof obj.changed === 'boolean' ? obj.changed : undefined;
  if (changed === false) verdict = 'sent_no_change';
  else if (opts.needReadback && opts.readbackConfirmed === false) {
    verdict = 'result_unknown';
    changed = undefined;
  } else if (changed === undefined && opts.verb !== 'fill' && !opts.readbackConfirmed && opts.verb !== 'install' && opts.verb !== 'terminate') {
    verdict = 'result_unknown';
  }

  const action = opts.action;
  if (action && action.kind === 'tap') {
    const exp = action.expect;
    const expGone = action.expectGone;
    if (exp || expGone) {
      const allText = `${JSON.stringify(affordanceTextList(obj))} ${visibleNames.join(' ')} ${Array.isArray(obj.text) ? obj.text.join(' ') : ''}`;
      if (exp && !allText.includes(exp)) verdict = 'not_settled';
      if (expGone && allText.includes(expGone)) verdict = 'not_settled';
    }
  }

  let obs: UiObservation | undefined;
  if (obj.screen || obj.affordances || obj.tree || obj.role) {
    try { obs = parseBaguetteDescribeUi(obj); } catch { obs = undefined; }
  }

  let used: 'accessibility' | 'touch' | 'paste' | 'type' | undefined = opts.usedFallback;
  if (obj.used === 'touch') used = 'touch';
  else if (obj.used === 'accessibility') used = 'accessibility';
  else if (!used && opts.verb === 'paste') used = 'paste';
  else if (!used && opts.verb === 'type') used = 'type';
  else if (!used && opts.verb === 'tap') used = 'accessibility';

  const hint = changed === false
    ? slice(`${typeof obj.hint === 'string' ? obj.hint + ' — ' : ''}action sent once, changed:false; not retried automatically`, 1000)
    : undefined;

  return UiActionResultSchema.parse({
    verdict,
    ok: verdict !== 'sent_no_change' || obj.ok !== false,
    ...(changed !== undefined ? { changed } : {}),
    ...(used !== undefined ? { used } : {}),
    summary: slice(errText || (verdict === 'confirmed' ? 'action confirmed' : `action ${verdict}`), 2000),
    ...(hint !== undefined ? { hint } : {}),
    ...(visibleNames.length > 0 ? { visibleNames } : {}),
    crashDetected: false,
    ...(obs ? { observation: obs } : {}),
    ...(opts.durationMs !== undefined ? { durationMs: opts.durationMs } : {}),
  });
}

function affordanceTextList(obj: Record<string, unknown>): string[] {
  const out: string[] = [];
  if (Array.isArray(obj.affordances)) {
    for (const a of obj.affordances) {
      if (isRecord(a)) {
        if (typeof a.label === 'string') out.push(a.label);
        if (Array.isArray(a.names)) for (const n of a.names) if (typeof n === 'string') out.push(n);
      }
    }
  }
  return out;
}

function slice(s: string, max: number): string {
  return String(s ?? '').slice(0, max);
}

export function defaultCapabilitiesForLease(lease: { platform: 'ios' | 'android'; kind: 'simulator' | 'emulator' | 'physical' }) {
  return defaultDeviceCapabilities(lease.platform, lease.kind);
}
