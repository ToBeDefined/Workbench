import { capabilityControlSpecs } from '@wb/contracts/control/forge';
import { capabilityLifecycleControlSpecs } from '@wb/contracts/control/registry';
import type { ControlMethodSpec, ControlRouter } from '@wb/contracts/control/core';
import type { CapabilityPackHost } from '@wb/capability-host/host';
import type { CapabilitySummary } from '@wb/contracts/capability';

export interface CapabilityControlContextLike {
  capabilityHost?: CapabilityPackHost | undefined;
  m4Services?: {
    capabilityHost?: CapabilityPackHost | undefined;
    reloadCapabilityPack?: ((packId?: string | undefined) => Promise<string[]> | string[]) | undefined;
  } | undefined;
  reloadCapabilityPack?: ((packId?: string | undefined) => Promise<string[]> | string[]) | undefined;
}

function resolveHost(ctx: Record<string, unknown>): CapabilityPackHost | undefined {
  const c = ctx as CapabilityControlContextLike;
  return (ctx.capabilityHost as CapabilityPackHost | undefined) ?? c.m4Services?.capabilityHost ?? c.capabilityHost;
}

function mustHost(ctx: Record<string, unknown>): CapabilityPackHost {
  const host = resolveHost(ctx);
  if (!host) throw new Error('CapabilityPackHost is not configured on daemon context');
  return host;
}

function summarize(host: CapabilityPackHost, includeDisabled: boolean): CapabilitySummary[] {
  return host.list({ includeDisabled }).map((c) => ({
    id: c.id,
    version: c.version,
    displayName: c.displayName,
    enabled: c.enabled,
    requiredScopes: c.requiredScopes ?? [],
    source: c.source,
    tools: c.tools ?? [],
  }));
}

export async function dispatchCapabilityMethod(
  method: string,
  req: Record<string, unknown>,
  ctx: Record<string, unknown>,
): Promise<unknown> {
  const host = mustHost(ctx);

  switch (method) {
    case 'capability.list':
      return { capabilities: summarize(host, req.includeDisabled !== false) };

    case 'capability.reload': {
      const packId = typeof req.packId === 'string' && req.packId ? req.packId : undefined;
      const c = ctx as CapabilityControlContextLike;
      const reloader = (ctx.reloadCapabilityPack as ((id?: string) => Promise<string[]> | string[]) | undefined) ?? c.m4Services?.reloadCapabilityPack;
      let reloaded: string[] = [];
      if (reloader) {
        reloaded = await reloader(packId);
      } else if (packId) {
        const before = host.list({ includeDisabled: true }).find((p) => p.id === packId);
        if (!before) {
          reloaded = [];
        } else if (!before.enabled) {
          await host.enable(packId);
          reloaded = [packId];
        } else {
          await host.disable(packId);
          await host.enable(packId);
          reloaded = [packId];
        }
      } else {
        const enabledIds = host.list({ includeDisabled: true }).filter((p) => p.enabled).map((p) => p.id);
        for (const id of enabledIds) {
          try {
            await host.disable(id);
            await host.enable(id);
            reloaded.push(id);
          } catch {
            // skip packs that cannot be re-enabled cleanly
          }
        }
      }
      const capabilities = summarize(host, true);
      return { reloaded, capabilities };
    }

    case 'capability.enable': {
      const packId = String(req.packId);
      await host.enable(packId);
      const caps = host.list({ includeDisabled: true });
      const found = caps.find((p) => p.id === packId);
      return { packId, enabled: found?.enabled ?? true, tools: found?.tools ?? [] };
    }

    case 'capability.disable': {
      const packId = String(req.packId);
      await host.disable(packId);
      const caps = host.list({ includeDisabled: true });
      const found = caps.find((p) => p.id === packId);
      return { packId, enabled: found?.enabled ?? false, tools: found?.tools ?? [] };
    }

    default:
      throw new Error(`Unsupported capability control method '${method}'`);
  }
}

export function register(router: ControlRouter, ctx: Record<string, unknown>): void {
  const specs: ControlMethodSpec[] = [
    ...(Object.values(capabilityControlSpecs) as ControlMethodSpec[]),
    ...(Object.values(capabilityLifecycleControlSpecs) as ControlMethodSpec[]),
  ];
  for (const spec of specs) {
    router.register(spec, async (req) => {
      return dispatchCapabilityMethod(spec.name, (req ?? {}) as Record<string, unknown>, ctx);
    });
  }
}

export const registerCapabilityRoutes = register;
export type { CapabilitySummary };
