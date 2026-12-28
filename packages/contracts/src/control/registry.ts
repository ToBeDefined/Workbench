import type { ControlMethodSpec } from './core.js';
import { coreControlSpecs } from './core.js';
import { sessionControlSpecs } from './session.js';
import { gateControlSpecs } from './gates.js';

export type { ControlMethodSpec } from './core.js';
export type SpecGroupInput =
  | readonly Record<string, ControlMethodSpec>[]
  | Record<string, Record<string, ControlMethodSpec>>
  | Iterable<Record<string, ControlMethodSpec>>;

export class ControlSpecRegistry {
  readonly specs: readonly ControlMethodSpec[];
  readonly byName: Readonly<Record<string, ControlMethodSpec>>;

  constructor(list: ControlMethodSpec[]) {
    const byName: Record<string, ControlMethodSpec> = {};
    for (const s of list) {
      if (Object.prototype.hasOwnProperty.call(byName, s.name)) {
        throw new Error(`Duplicate control method name '${s.name}' in registry`);
      }
      byName[s.name] = s;
    }
    this.byName = Object.freeze(byName);
    this.specs = Object.freeze([...list]);
    Object.freeze(this);
  }

  get size(): number {
    return this.specs.length;
  }

  methods(): string[] {
    return Object.keys(this.byName).sort();
  }

  has(name: string): boolean {
    return Object.prototype.hasOwnProperty.call(this.byName, name);
  }

  get(name: string): ControlMethodSpec | undefined {
    return this.byName[name];
  }

  entries(): Array<[string, ControlMethodSpec]> {
    return Object.entries(this.byName);
  }

  [Symbol.iterator](): Iterator<ControlMethodSpec> {
    return this.specs[Symbol.iterator]();
  }
}

function flattenGroups(groups: SpecGroupInput): ControlMethodSpec[] {
  if (Array.isArray(groups)) {
    return (groups as readonly Record<string, ControlMethodSpec>[]).flatMap((g) => collectFromGroup(g));
  }
  const maybeIterable = (groups as Iterable<Record<string, ControlMethodSpec>>)[Symbol.iterator];
  if (typeof maybeIterable === 'function') {
    return [...(groups as Iterable<Record<string, ControlMethodSpec>>)].flatMap((g) => collectFromGroup(g));
  }
  return Object.values(groups as Record<string, Record<string, ControlMethodSpec>>).flatMap((g) =>
    collectFromGroup(g)
  );
}

function collectFromGroup(group: Record<string, ControlMethodSpec> | undefined | null): ControlMethodSpec[] {
  if (!group || typeof group !== 'object') return [];
  return Object.entries(group).map(([key, spec]) => {
    if (!spec || typeof spec.name !== 'string') {
      throw new Error(`Invalid ControlMethodSpec under key '${key}'`);
    }
    if (spec.name !== key) {
      throw new Error(`ControlMethodSpec key '${key}' does not match spec.name '${spec.name}'`);
    }
    return spec;
  });
}

export function composeControlSpecs(groups: SpecGroupInput): ControlSpecRegistry {
  return new ControlSpecRegistry(flattenGroups(groups));
}

export function assertRegistryMatchesRouterMethods(registryLike: ControlSpecRegistry | { methods(): string[] } | readonly ControlMethodSpec[], routerMethods: string[]): void {
  const expected = (
    registryLike instanceof ControlSpecRegistry
      ? registryLike.methods()
      : 'methods' in (registryLike as object) && typeof (registryLike as { methods?: unknown }).methods === 'function'
        ? (registryLike as { methods(): string[] }).methods()
        : (registryLike as readonly ControlMethodSpec[]).map((s) => s.name).sort()
  ).slice().sort();
  const actual = [...routerMethods].sort();
  const missingInRouter = expected.filter((m) => !actual.includes(m));
  const extraInRouter = actual.filter((m) => !expected.includes(m));
  if (missingInRouter.length || extraInRouter.length) {
    throw new Error(
      `Control router methods do not match registry. Only in registry: [${missingInRouter.join(', ')}]; only in router: [${extraInRouter.join(', ')}]`
    );
  }
}

export const registry: ControlSpecRegistry = composeControlSpecs([coreControlSpecs, sessionControlSpecs, gateControlSpecs]);
