import type { ToolRegistry } from '@wb/tool-gateway/registry';
import {
  createForgeToolDefs,
  registerForgeTools,
  type CreateForgeToolsOptions,
  type ForgeToolProvider,
} from './tools.js';
import { resolveRemoteUrl, type ParsedGitRemote, type RemoteExecGitFn } from './remote-url.js';

export { createForgeToolDefs, registerForgeTools } from './tools.js';
export type { CreateForgeToolsOptions, ForgeToolProvider } from './tools.js';

export interface ResolvedForgeTarget {
  provider: ForgeToolProvider;
  forgeKind: string;
  remote: ParsedGitRemote;
}

export class ForgeRegistry {
  private readonly providers = new Map<string, ForgeToolProvider>();
  private readonly hostKinds = new Map<string, string>();

  register(forgeKind: string, provider: ForgeToolProvider): void {
    if (typeof forgeKind !== 'string' || !forgeKind.trim()) throw new Error('forgeKind must be a non-empty string');
    if (!provider || typeof provider.getChangeRequest !== 'function') {
      throw new Error('ForgeRegistry provider must implement ForgeProvider (getChangeRequest missing)');
    }
    this.providers.set(forgeKind, provider);
  }

  unregister(forgeKind: string): boolean {
    return this.providers.delete(forgeKind);
  }

  get(forgeKind: string): ForgeToolProvider | undefined {
    return this.providers.get(forgeKind);
  }

  listKinds(): string[] {
    return Array.from(this.providers.keys()).sort();
  }

  registerHost(host: string, forgeKind: string): void {
    if (!this.providers.has(forgeKind)) throw new Error(`cannot map host '${host}' to unregistered forgeKind '${forgeKind}'`);
    this.hostKinds.set(host.toLowerCase(), forgeKind);
  }

  resolveForRepo(repoRootOrRemote: string, opts: { execGit?: RemoteExecGitFn | undefined } = {}): ResolvedForgeTarget | undefined {
    const remote = resolveRemoteUrl(repoRootOrRemote, opts.execGit ? { execGit: opts.execGit } : {});
    if (!remote) return undefined;
    const kind = this.hostKinds.get(remote.host.toLowerCase()) ?? remote.forgeKind;
    const provider = this.providers.get(kind) ?? (kind !== 'gitlab' ? this.providers.get('gitlab') : undefined);
    if (!provider) return undefined;
    return { provider, forgeKind: kind, remote };
  }

  resolveProviderForRepo(repoRootOrRemote: string, opts: { execGit?: RemoteExecGitFn } = {}): ForgeToolProvider | undefined {
    return this.resolveForRepo(repoRootOrRemote, opts)?.provider;
  }
}

/**
 * Registers the 8 forge_* tools bound to a ForgeRegistry (resolving provider from args.repoRoot/remote or defaultProvider).
 */
export function registerForgeToolsForRegistry(
  registry: ToolRegistry,
  forgeRegistry: ForgeRegistry,
  opts: CreateForgeToolsOptions & { repoRootOrRemote?: string; defaultProvider?: ForgeToolProvider } = {},
): ReturnType<typeof createForgeToolDefs> {
  const bound: CreateForgeToolsOptions = {
    ...opts,
    resolveProvider: opts.resolveProvider ?? ((args, ctx) => {
      if (opts.defaultProvider) return opts.defaultProvider;
      const targetRef = typeof args.repoRootOrRemote === 'string' ? args.repoRootOrRemote : opts.repoRootOrRemote;
      if (targetRef) {
        const resolved = forgeRegistry.resolveForRepo(targetRef);
        if (resolved) return resolved.provider;
      }
      if (opts.provider) return opts.provider;
      void ctx;
      throw new Error('no forge provider resolved for this tool call');
    }),
  };
  return registerForgeTools(registry, bound);
}
