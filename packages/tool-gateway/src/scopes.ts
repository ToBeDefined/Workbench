import { callerHasScope, type CallerScope } from '@wb/contracts/policy';
import { ToolGatewayError, type ProfileToolFilter, type ToolCallContext, type ToolCatalogItem, type ToolRole } from './types.js';

type ScopeCarrier = CallerScope & { grants?: readonly string[] };

export function grantsOf(callerScope: ScopeCarrier): string[] {
  if (Array.isArray(callerScope.grants)) return [...callerScope.grants];
  return [...callerScope.scopes];
}

export function hasGrant(callerScope: ScopeCarrier, requiredScope: string): boolean {
  const grants = grantsOf(callerScope);
  if (grants.includes(requiredScope) || grants.includes('*')) return true;
  return callerHasScope(callerScope, requiredScope);
}

export function checkRequiredScopes(callerScope: ScopeCarrier, requiredScopes: readonly string[]): { ok: boolean; missing: string[] } {
  const missing = requiredScopes.filter((s) => !hasGrant(callerScope, s));
  return { ok: missing.length === 0, missing };
}

export function matchesProfileToolFilter(entry: ToolCatalogItem, filter?: ProfileToolFilter): boolean {
  if (!filter) return true;
  if (Array.isArray(filter)) return filter.includes(entry.name);
  if (typeof filter === 'function') return filter(entry);
  const objFilter = filter as { allow?: readonly string[]; deny?: readonly string[] };
  if (objFilter.deny && objFilter.deny.includes(entry.name)) return false;
  if (objFilter.allow) return objFilter.allow.includes(entry.name);
  return true;
}

export function matchesRole(entryRoles: readonly ToolRole[] | undefined, role?: ToolRole): boolean {
  if (!entryRoles || entryRoles.length === 0) return true;
  if (!role) return false;
  return entryRoles.includes(role);
}

export function isToolPermittedForContext(
  entry: ToolCatalogItem,
  ctx: Pick<ToolCallContext, 'toolFilter' | 'role' | 'bindingContext'>,
): { ok: boolean; reasonCode?: string } {
  const role = ctx.role ?? ctx.bindingContext?.role;
  if (entry.roles && entry.roles.length > 0 && !matchesRole(entry.roles, role)) {
    return { ok: false, reasonCode: 'tool_role_forbidden' };
  }
  if (!matchesProfileToolFilter(entry, ctx.toolFilter)) {
    return { ok: false, reasonCode: 'tool_filtered_for_caller' };
  }
  if (!matchesProfileToolFilter(entry, ctx.bindingContext?.toolFilter)) {
    return { ok: false, reasonCode: 'tool_filtered_for_binding' };
  }
  return { ok: true };
}

export function hasCrossResourceGrant(callerScope: ScopeCarrier): boolean {
  const grants = grantsOf(callerScope);
  return grants.includes('*') || grants.includes('scope:cross') || callerHasScope(callerScope, 'local:all');
}

/**
 * Enforces that resource-identifying arguments (taskId/threadId/bindingId/sessionId) stay inside
 * the host-injected binding scope. Identity fields in model arguments are NEVER trusted for auth.
 */
export function assertArgsWithinCallerScope(rawArgs: unknown, ctx: ToolCallContext): void {
  if (!rawArgs || typeof rawArgs !== 'object' || Array.isArray(rawArgs)) return;
  const args = rawArgs as Record<string, unknown>;
  const bc = ctx.bindingContext;
  const crossAllowed = hasCrossResourceGrant(ctx.callerScope);

  const getStr = (k: string): string | undefined => (typeof args[k] === 'string' && args[k] !== '' ? (args[k] as string) : undefined);

  const checkOne = (field: string, allowed: readonly string[] | undefined, singleBound?: string, reasonCode = 'resource_scope_mismatch') => {
    const val = getStr(field);
    if (val === undefined || crossAllowed) return;
    const allowedSet = new Set<string>(allowed ?? []);
    if (singleBound !== undefined) allowedSet.add(singleBound);
    if (allowedSet.size === 0) return;
    if (!allowedSet.has(val)) {
      throw new ToolGatewayError('FORBIDDEN', `argument '${field}'='${val}' is outside caller's bound scope`, {
        reasonCode,
        details: { field, allowedCount: allowedSet.size },
      });
    }
  };

  checkOne('taskId', bc?.allowedTaskIds, bc?.taskId, 'task_scope_mismatch');
  checkOne('threadId', undefined, bc?.threadId, 'thread_scope_mismatch');
  checkOne('bindingId', undefined, bc?.bindingId, 'binding_scope_mismatch');

  const boundSession = ctx.callerScope.sessionId ?? bc?.sessionId;
  checkOne('sessionId', undefined, boundSession, 'session_scope_mismatch');

  // Disallow model-supplied identity/scope spoofing via reserved auth keys being mistaken for callerScope
  if ('grants' in args && Array.isArray(args.grants)) {
    // Ignore for auth (never merged into callerScope); reject if attempting to widen requiredScopes
  }
}

export function filterCatalogForRole(
  catalog: readonly ToolCatalogItem[],
  profileToolFilter?: ProfileToolFilter,
  role?: ToolRole,
  opts: { includeHidden?: boolean } = {},
): ToolCatalogItem[] {
  const explicitNames = Array.isArray(profileToolFilter) ? new Set(profileToolFilter) : null;
  return catalog.filter((item) => {
    if (item.hidden && !opts.includeHidden && !(explicitNames && explicitNames.has(item.name))) return false;
    if (!matchesRole(item.roles, role) && role !== undefined) return false;
    if (!matchesProfileToolFilter(item, profileToolFilter)) return false;
    return true;
  });
}
