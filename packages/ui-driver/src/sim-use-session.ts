import type { SimUseParsedOutline } from './sim-use-outline.js';
import { parseSimUseOutputToOutline, hasWholeNewScreenSignal, detectCrashBanner, shaOutlineToken } from './sim-use-outline.js';

export interface DeviceOutlineState {
  generation: number;
  token: string;
  needsObserve: boolean;
  refs: Map<string, SimUseParsedOutline['entries'][number]>;
  crashLatched: boolean;
  lastCrashBanner?: string | undefined;
  updatedAt: number;
}

export class SimUseSessionTracker {
  private readonly states = new Map<string, DeviceOutlineState>();
  private seq = 0;

  private stateFor(deviceId: string): DeviceOutlineState {
    let s = this.states.get(deviceId);
    if (!s) {
      s = {
        generation: 0,
        token: 'gen-0',
        needsObserve: true,
        refs: new Map(),
        crashLatched: false,
        updatedAt: Date.now(),
      };
      this.states.set(deviceId, s);
    }
    return s;
  }

  recordObservation(deviceId: string, input: string | SimUseParsedOutline): { generation: number; token: string; entryCount: number } {
    const parsed = typeof input === 'string' ? parseSimUseOutputToOutline(input) : input;
    const s = this.stateFor(deviceId);
    this.seq += 1;
    s.generation += 1;
    s.token = `g${s.generation}-${shaOutlineToken(parsed.rawText + ':' + this.seq).slice(0, 8)}`;
    s.refs = new Map(parsed.entries.map((e) => [e.alias, e]));
    s.needsObserve = false;
    s.updatedAt = Date.now();

    if (parsed.crashDetected) {
      this.markCrash(deviceId, parsed.crashBanner);
    }
    return { generation: s.generation, token: s.token, entryCount: s.refs.size };
  }

  currentToken(deviceId: string): string | null {
    const s = this.states.get(deviceId);
    return s ? s.token : null;
  }

  needsObserve(deviceId: string): boolean {
    const s = this.states.get(deviceId);
    return s ? s.needsObserve : true;
  }

  hasRef(deviceId: string, alias: string): boolean {
    return this.states.get(deviceId)?.refs.has(alias) ?? false;
  }

  getRefEntry(deviceId: string, alias: string): SimUseParsedOutline['entries'][number] | undefined {
    return this.states.get(deviceId)?.refs.get(alias);
  }

  noteWholeNewScreen(deviceId: string): string {
    const s = this.stateFor(deviceId);
    this.seq += 1;
    s.generation += 1;
    s.token = `g${s.generation}-${shaOutlineToken('whole-new-screen:' + s.generation + ':' + this.seq).slice(0, 8)}`;
    // Old @N aliases are invalidated until a fresh `ui` observation lands.
    s.refs.clear();
    s.needsObserve = true;
    s.updatedAt = Date.now();
    return s.token;
  }

  inspectCommandOutput(deviceId: string, outputText: string): { wholeNewScreen: boolean; crashDetected: boolean } {
    const crashBanner = detectCrashBanner(outputText);
    const whole = hasWholeNewScreenSignal(outputText);
    if (crashBanner) this.markCrash(deviceId, crashBanner);
    if (whole) this.noteWholeNewScreen(deviceId);
    return { wholeNewScreen: whole, crashDetected: Boolean(crashBanner) };
  }

  checkRefFresh(deviceId: string, aliasOrAction: string | { ref?: string | undefined }, expectedToken?: string | undefined): { ok: true } | { ok: false; reason: string; staleRef: true } {
    const alias = typeof aliasOrAction === 'string' ? aliasOrAction : aliasOrAction.ref ?? '';
    if (!alias.startsWith('@')) return { ok: true };
    const s = this.states.get(deviceId);
    if (!s) {
      return { ok: false, reason: 'stale_ref: no outline snapshot yet; call observe (ui) before tapping @N', staleRef: true };
    }
    if (expectedToken !== undefined && expectedToken !== s.token) {
      return { ok: false, reason: `stale_ref: outline token '${expectedToken}' does not match current '${s.token}'`, staleRef: true };
    }
    if (s.needsObserve || !s.refs.has(alias)) {
      return { ok: false, reason: `stale_ref: ${alias} is not bound to a current outline (whole new screen or screen change occurred); call observe first`, staleRef: true };
    }
    return { ok: true };
  }

  markCrash(deviceId: string, banner?: string): void {
    const s = this.stateFor(deviceId);
    s.crashLatched = true;
    if (banner !== undefined) s.lastCrashBanner = banner;
  }

  isCrashLatched(deviceId: string): boolean {
    return this.states.get(deviceId)?.crashLatched ?? false;
  }

  clearCrashBaseline(deviceId: string): void {
    const s = this.stateFor(deviceId);
    s.crashLatched = false;
    s.lastCrashBanner = undefined;
  }

  resetDevice(deviceId: string): void {
    this.states.delete(deviceId);
  }
}
