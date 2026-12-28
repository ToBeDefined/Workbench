import { redactSecrets } from '@wb/policy/redact';
import {
  DEFAULT_WB_RESOURCE_WHITELIST,
  parseAndValidateWbUri,
  type ParsedWbUri,
  type UriProviderEntry,
  type UriProviderHandler,
  type UriReadWriteContext,
  type UriResourceResult,
} from './uri-provider.js';

export interface HostUriResultLike {
  content?: string;
  contentType?: string;
  notes?: string[];
  immutable?: boolean;
  isError?: boolean;
  error?: string;
}

export type UriSchemeHandler = (url: string, parsed: ParsedWbUri, ctx: UriReadWriteContext) => Promise<UriResourceResult> | UriResourceResult;

export interface UriRouterOptions {
  allowedWbResources?: readonly string[];
}

export class UriRouter {
  private readonly schemeHandlers = new Map<string, UriSchemeHandler>();
  private readonly resourceProviders = new Map<string, UriProviderEntry>();
  private readonly allowedWbResources: readonly string[];

  constructor(options: UriRouterOptions = {}) {
    this.allowedWbResources = options.allowedWbResources ?? [...DEFAULT_WB_RESOURCE_WHITELIST];
    this.schemeHandlers.set('wb', (url, _parsed, ctx) => this.routeWbResource(url, ctx));
  }

  registerScheme(scheme: string, handler: UriSchemeHandler): () => void {
    const s = scheme.toLowerCase().replace(/:$/, '');
    if (!/^[a-z][a-z0-9+.-]*$/.test(s)) throw new Error(`invalid URI scheme '${scheme}'`);
    this.schemeHandlers.set(s, handler);
    return () => {
      if (this.schemeHandlers.get(s) === handler) this.schemeHandlers.delete(s);
    };
  }

  unregisterScheme(scheme: string): void {
    this.schemeHandlers.delete(scheme.toLowerCase());
  }

  registerResourceProvider(host: string, provider: UriProviderHandler, opts: { description?: string; readOnly?: boolean } = {}): () => void {
    const h = host.toLowerCase();
    if (!h || !/^[a-z][a-z0-9_-]*$/.test(h)) throw new Error(`invalid wb resource host '${host}'`);
    const entry: UriProviderEntry = { host: h, handler: provider, ...(opts.description !== undefined ? { description: opts.description } : {}), ...(opts.readOnly !== undefined ? { readOnly: opts.readOnly } : {}) };
    this.resourceProviders.set(h, entry);
    return () => {
      if (this.resourceProviders.get(h) === entry) this.resourceProviders.delete(h);
    };
  }

  registerMany(entries: readonly UriProviderEntry[]): () => void {
    const disposers = entries.map((e) => this.registerResourceProvider(e.host, e.handler, e));
    return () => { for (const d of disposers) d(); };
  }

  hasScheme(scheme: string): boolean {
    return this.schemeHandlers.has(scheme.toLowerCase());
  }

  listSchemes(): Array<{ scheme: string; description?: string; writable: boolean; immutable?: boolean }> {
    return [...this.schemeHandlers.keys()].map((scheme) => ({
      scheme,
      description: scheme === 'wb' ? 'Workbench context and artifact resources (capsule, artifact, diff, context, plan)' : `${scheme} resources`,
      writable: scheme !== 'wb',
      immutable: false,
    }));
  }

  private async routeWbResource(rawUrl: string, ctx: UriReadWriteContext): Promise<UriResourceResult> {
    const parsed = parseAndValidateWbUri(rawUrl, { allowedResources: this.allowedWbResources });
    if (!parsed.ok) {
      return { isError: true, error: parsed.message, notes: [parsed.reasonCode] };
    }
    const provider = this.resourceProviders.get(parsed.uri.resource);
    if (!provider) {
      return {
        isError: true,
        error: `No wb:// provider registered for resource '${parsed.uri.resource}'`,
        notes: ['resource_provider_not_registered'],
      };
    }
    if (ctx.operation === 'write' && provider.readOnly === true) {
      return { isError: true, error: `wb://${parsed.uri.resource} is read-only`, notes: ['resource_read_only'] };
    }
    return provider.handler(parsed.uri, ctx);
  }

  async read(url: string, ctx: Partial<UriReadWriteContext> = {}): Promise<HostUriResultLike> {
    return this.route(url, { signal: ctx.signal ?? new AbortController().signal, operation: 'read', ...ctx });
  }

  async write(url: string, content: string, ctx: Partial<UriReadWriteContext> = {}): Promise<HostUriResultLike> {
    return this.route(url, { ...ctx, signal: ctx.signal ?? new AbortController().signal, operation: 'write', content });
  }

  async route(rawUrl: unknown, ctx: UriReadWriteContext): Promise<HostUriResultLike> {
    try {
      if (typeof rawUrl !== 'string') return { isError: true, error: 'URI must be a string' };
      const m = /^([A-Za-z][A-Za-z0-9+.-]*):/.exec(rawUrl);
      if (!m) return { isError: true, error: 'URI missing scheme' };
      const scheme = m[1]!.toLowerCase();
      const handler = this.schemeHandlers.get(scheme);
      if (!handler) return { isError: true, error: `Unknown URI scheme '${scheme}'` };

      if (scheme === 'wb') {
        // Validate first; scheme handlers registered for wb receive validated parse
        const p = parseAndValidateWbUri(rawUrl, { allowedResources: this.allowedWbResources });
        if (!p.ok) return { isError: true, error: p.message, notes: [p.reasonCode] };
        const res = await handler(rawUrl, p.uri, ctx);
        return toHostUriResult(res);
      }

      const dummyUrl = new URL(rawUrl);
      const parsedShim: ParsedWbUri = {
        raw: rawUrl,
        url: dummyUrl,
        resource: dummyUrl.hostname.toLowerCase(),
        segments: dummyUrl.pathname.split('/').filter(Boolean),
        query: dummyUrl.searchParams,
      };
      const res = await handler(rawUrl, parsedShim, ctx);
      return toHostUriResult(res);
    } catch (err) {
      const msg = String(redactSecrets(err instanceof Error ? err.message : String(err))).slice(0, 400);
      return { isError: true, error: msg || 'URI handler error' };
    }
  }
}

function toHostUriResult(res: UriResourceResult | undefined): HostUriResultLike {
  if (!res || typeof res !== 'object') return { isError: true, error: 'URI provider returned empty result' };
  if (res.isError || (res.error !== undefined && res.content === undefined)) {
    return {
      isError: true,
      error: String(res.error || 'URI provider error').slice(0, 2_000),
      ...(res.notes !== undefined ? { notes: res.notes } : {}),
    };
  }
  return {
    content: typeof res.content === 'string' ? res.content : '',
    contentType: typeof res.contentType === 'string' ? res.contentType : 'text/plain',
    ...(res.notes !== undefined ? { notes: res.notes } : {}),
    ...(res.immutable !== undefined ? { immutable: res.immutable } : {}),
    isError: false,
  };
}

export function createUriRouter(options: UriRouterOptions = {}): UriRouter {
  return new UriRouter(options);
}
