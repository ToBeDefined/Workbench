import { z, type ZodType } from 'zod';
import { ToolGatewayError } from './types.js';

function isRecord(v: unknown): v is Record<string, unknown> {
  return typeof v === 'object' && v !== null && !Array.isArray(v);
}

function collectRefsAndDefs(node: unknown, refs: string[], defs: Set<string>): void {
  if (Array.isArray(node)) {
    for (const item of node) collectRefsAndDefs(item, refs, defs);
    return;
  }
  if (!isRecord(node)) return;
  for (const [k, v] of Object.entries(node)) {
    if ((k === 'definitions' || k === '$defs') && isRecord(v)) {
      for (const defKey of Object.keys(v)) defs.add(defKey);
      for (const item of Object.values(v)) collectRefsAndDefs(item, refs, defs);
      continue;
    }
    if (k === '$ref' && typeof v === 'string') refs.push(v);
    if (k !== 'definitions' && k !== '$defs') collectRefsAndDefs(v, refs, defs);
  }
}

export function zodToToolJsonSchema(schema: ZodType): Record<string, unknown> {
  let raw: Record<string, unknown>;
  try {
    raw = z.toJSONSchema(schema, {
      io: 'input',
      target: 'draft-7',
      unrepresentable: 'any',
      reused: 'inline',
      override: (ctx) => {
        const defType = (ctx.zodSchema as unknown as { _zod?: { def?: { type?: string } } })._zod?.def?.type;
        if (defType === 'date') {
          ctx.jsonSchema.type = 'string';
          ctx.jsonSchema.format = 'date-time';
        }
      },
    }) as Record<string, unknown>;
  } catch (err) {
    throw new ToolGatewayError('INVALID_INPUT', `inputSchema cannot be converted to JSON Schema: ${err instanceof Error ? err.message : String(err)}`, {
      reasonCode: 'schema_conversion_failed',
    });
  }

  const serialized = JSON.parse(JSON.stringify(raw)) as Record<string, unknown>;
  delete serialized.$schema;

  // Normalize any $defs refs to draft-07 definitions for maximum omp/MCP client compatibility
  if (isRecord(serialized.$defs)) {
    serialized.definitions = { ...(isRecord(serialized.definitions) ? serialized.definitions : {}), ...serialized.$defs };
    delete serialized.$defs;
  }

  const rewriteRefs = (node: unknown): void => {
    if (Array.isArray(node)) {
      for (const item of node) rewriteRefs(item);
      return;
    }
    if (!isRecord(node)) return;
    if (typeof node.$ref === 'string' && node.$ref.startsWith('#/$defs/')) {
      node.$ref = `#/definitions/${node.$ref.slice('#/$defs/'.length)}`;
    }
    for (const [k, v] of Object.entries(node)) {
      if (k !== '$ref') rewriteRefs(v);
    }
  };
  rewriteRefs(serialized);

  const refs: string[] = [];
  const defs = new Set<string>();
  collectRefsAndDefs(serialized, refs, defs);
  for (const ref of refs) {
    if (ref.startsWith('#/definitions/')) {
      const key = decodeURIComponent(ref.slice('#/definitions/'.length)).split('/')[0]!;
      if (!defs.has(key)) {
        throw new ToolGatewayError('INVALID_INPUT', `inputSchema contains dangling JSON Schema $ref '${ref}'`, { reasonCode: 'dangling_schema_ref' });
      }
    }
  }

  const isObjectRoot =
    serialized.type === 'object' ||
    (Array.isArray(serialized.anyOf) && serialized.anyOf.every((v) => isRecord(v) && v.type === 'object')) ||
    (Array.isArray(serialized.oneOf) && serialized.oneOf.every((v) => isRecord(v) && v.type === 'object'));

  if (!isObjectRoot) {
    throw new ToolGatewayError('INVALID_INPUT', 'tool inputSchema must describe a JSON object at root', { reasonCode: 'input_schema_not_object' });
  }
  if (serialized.type === undefined) serialized.type = 'object';
  if (!isRecord(serialized.properties) && serialized.type === 'object' && !serialized.anyOf && !serialized.oneOf) {
    serialized.properties = {};
  }
  return serialized;
}

export const toToolJsonSchema = zodToToolJsonSchema;

export function validateToolParametersJsonSchema(parameters: Record<string, unknown>): { ok: boolean; issues: string[] } {
  const issues: string[] = [];
  if (!isRecord(parameters)) return { ok: false, issues: ['parameters must be an object'] };
  if (parameters.type !== 'object' && !parameters.anyOf && !parameters.oneOf) issues.push('root type must be object');
  if ('$schema' in parameters) issues.push('$schema should be omitted for MCP/omp parameters');
  if ('$defs' in parameters) issues.push('use draft-07 definitions instead of $defs');
  if (parameters.properties !== undefined && !isRecord(parameters.properties)) issues.push('properties must be an object');
  if (parameters.required !== undefined) {
    if (!Array.isArray(parameters.required) || !parameters.required.every((r) => typeof r === 'string')) {
      issues.push('required must be string[]');
    } else if (isRecord(parameters.properties)) {
      for (const r of parameters.required as string[]) {
        if (!(r in parameters.properties)) issues.push(`required field '${r}' missing from properties`);
      }
    }
  }
  const refs: string[] = [];
  const defs = new Set<string>();
  collectRefsAndDefs(parameters, refs, defs);
  for (const ref of refs) {
    if (ref.startsWith('#/definitions/')) {
      const key = ref.slice('#/definitions/'.length).split('/')[0]!;
      if (!defs.has(key)) issues.push(`unresolved $ref ${ref}`);
    }
  }
  return { ok: issues.length === 0, issues };
}
