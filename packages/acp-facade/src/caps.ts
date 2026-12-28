export const FACADE_PROTOCOL_VERSION = 1;

export interface FacadeCapsOptions {
  forkEnabled?: boolean;
  httpMcp?: boolean;
  sseMcp?: boolean;
  agentName?: string;
  version?: string;
  authMethods?: unknown[];
}

export function isFacadeForkEnabled(env: Record<string, string | undefined> = process.env): boolean {
  return env.WB_FACADE_FORK === '1';
}

export function buildSessionCapabilities(opts: FacadeCapsOptions = {}): Record<string, unknown> {
  const caps: Record<string, unknown> = {
    list: {},
    resume: {},
    close: {},
  };
  if (opts.forkEnabled) caps.fork = {};
  return caps;
}

export function buildAgentCapabilities(opts: FacadeCapsOptions = {}): Record<string, unknown> {
  return {
    loadSession: true,
    promptCapabilities: {
      image: false,
      audio: false,
      embeddedContext: true,
    },
    mcpCapabilities: {
      http: opts.httpMcp !== false,
      sse: opts.sseMcp === true,
    },
    sessionCapabilities: buildSessionCapabilities(opts),
  };
}

export function buildInitializeResult(opts: FacadeCapsOptions = {}): Record<string, unknown> {
  return {
    protocolVersion: FACADE_PROTOCOL_VERSION,
    agentCapabilities: buildAgentCapabilities(opts),
    authMethods: opts.authMethods ? [...opts.authMethods] : [],
    agentInfo: {
      name: opts.agentName ?? 'workbench-acp-facade',
      version: opts.version ?? '0.1.0',
    },
    _meta: {
      steering: {
        supported: true,
      },
    },
  };
}
