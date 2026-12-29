import { redactStringPatterns } from '@wb/policy/redact';

const SENSITIVE_HEADER_RE = /\b(PRIVATE-TOKEN|Authorization|X-Gitlab-Token|private_token|access_token|oauth_token)(\s*[:=]\s*)([^\s,;"'}]+)/gi;

export function redactGlabText(text: unknown, extraSecrets: readonly string[] = []): string {
  if (text === undefined || text === null) return '';
  let s = String(text);
  s = s.replace(SENSITIVE_HEADER_RE, (_m, k: string, sep: string) => `${k}${sep}<redacted>`);
  s = redactStringPatterns(s);
  for (const secret of extraSecrets) {
    if (typeof secret === 'string' && secret.length >= 4) {
      s = s.split(secret).join('<redacted>');
    }
  }
  return s;
}

export interface GlabErrorOptions {
  code?: string | undefined;
  reasonCode?: string | undefined;
  statusCode?: number | undefined;
  method?: string | undefined;
  endpoint?: string | undefined;
  stderr?: string | undefined;
  stdout?: string | undefined;
  argv?: string[] | undefined;
  cause?: unknown;
  details?: Record<string, unknown> | undefined;
  retryable?: boolean | undefined;
  secrets?: readonly string[] | undefined;
  message?: string | undefined;
}

export class GlabError extends Error {
  readonly code: string;
  readonly domainCode: string;
  readonly reasonCode?: string | undefined;
  readonly statusCode?: number | undefined;
  readonly method?: string | undefined;
  readonly endpoint?: string | undefined;
  readonly stderr: string;
  readonly stdout: string;
  readonly argv: string[];
  readonly retryable: boolean;
  readonly details: Record<string, unknown>;

  constructor(message: string, opts: GlabErrorOptions = {}) {
    super(redactGlabText(message, opts.secrets ?? []), opts.cause !== undefined ? { cause: opts.cause } : undefined);
    this.name = new.target.name;
    this.code = opts.code ?? 'GITLAB_API_ERROR';
    this.domainCode = opts.code ?? 'GITLAB_API_ERROR';
    this.reasonCode = opts.reasonCode;
    this.statusCode = opts.statusCode;
    this.method = opts.method;
    this.endpoint = opts.endpoint;
    this.stderr = redactGlabText(opts.stderr, opts.secrets ?? []).slice(0, 8192);
    this.stdout = redactGlabText(opts.stdout, opts.secrets ?? []).slice(0, 8192);
    this.argv = Array.isArray(opts.argv) ? opts.argv.map((a) => redactGlabText(a, opts.secrets ?? [])) : [];
    this.retryable = opts.retryable ?? false;
    this.details = redactSecretsRecord(opts.details ?? {}, opts.secrets ?? []);
  }

  toDomainError(): Record<string, unknown> {
    return {
      code: this.domainCode,
      message: this.message,
      reasonCode: this.reasonCode ?? this.code.toLowerCase(),
      retryable: this.retryable,
      details: this.details,
    };
  }
}

function redactSecretsRecord(rec: Record<string, unknown>, secrets: readonly string[]): Record<string, unknown> {
  const out: Record<string, unknown> = {};
  for (const [k, v] of Object.entries(rec)) {
    if (typeof v === 'string') out[k] = redactGlabText(v, secrets);
    else if (v && typeof v === 'object' && !Array.isArray(v)) out[k] = redactSecretsRecord(v as Record<string, unknown>, secrets);
    else out[k] = v;
  }
  return out;
}

export interface UnknownMutationOptions {
  method?: string | undefined;
  endpoint: string;
  timeoutMs?: number | undefined;
  statusCode?: number | undefined;
  message?: string | undefined;
  cause?: unknown;
  stderr?: string | undefined;
  stdout?: string | undefined;
  argv?: string[] | undefined;
  secrets?: readonly string[] | undefined;
}

export class UnknownMutationOutcomeError extends GlabError {
  readonly suggestedCheck: string;

  constructor(opts: UnknownMutationOptions) {
    const method = (opts.method ?? 'POST').toUpperCase();
    const suggestedCheck = buildSuggestedCheck(opts.endpoint, method);
    super(
      opts.message ??
        `GitLab mutation outcome unknown after ${method} ${opts.endpoint} (${opts.timeoutMs !== undefined ? `timed out after ${opts.timeoutMs}ms` : opts.statusCode !== undefined ? `HTTP ${opts.statusCode} / network failure` : 'transport failure'}). Request is NOT retried automatically; verify server state before retrying.`,
      {
        code: 'UNKNOWN_MUTATION_OUTCOME',
        reasonCode: 'mutation_outcome_unknown_no_retry',
        statusCode: opts.statusCode,
        method,
        endpoint: opts.endpoint,
        retryable: false,
        stderr: opts.stderr,
        stdout: opts.stdout,
        argv: opts.argv,
        secrets: opts.secrets,
        cause: opts.cause,
        details: {
          endpoint: opts.endpoint,
          method,
          suggestedCheck,
          ...(opts.timeoutMs !== undefined ? { timeoutMs: opts.timeoutMs } : {}),
        },
      },
    );
    this.suggestedCheck = suggestedCheck;
    if (opts.timeoutMs !== undefined) this.timeoutMsValue = opts.timeoutMs;
  }

  readonly timeoutMsValue?: number;

  get timeoutMs(): number | undefined {
    return this.timeoutMsValue;
  }
}

function buildSuggestedCheck(endpoint: string, method: string): string {
  if (/merge_requests/.test(endpoint)) {
    return 'GET projects/:id/merge_requests?source_branch=...&state=opened 核对目标分支是否已存在 MR（先查后写幂等复用），确认不存在或状态后再决定是否重试';
  }
  if (/notes|discussions/.test(endpoint)) {
    return 'GET 该 MR/讨论的 notes 列表并按隐藏 marker 或 logicalKey 查找已存在评论，命中则 PUT 更新原 note，勿直接重发 POST';
  }
  if (/jobs\/.+\/retry/.test(endpoint)) {
    return 'GET pipeline/jobs 列表核对该 job 当前状态是否已 queued/running/pending，已重跑则无需重复 retry';
  }
  if (/uploads/.test(endpoint)) {
    return '检查响应是否已返回 markdown/url；如无法确认，在报告里检查是否已包含同一上传文件 URL 后再补传';
  }
  return `先执行只读 GET 查询 ${endpoint} 相关资源列表/详情，核对服务端当前状态是否已包含本次 ${method} 变更，确认未生效后再人工或策略审批重试`;
}

type RateLimitOpts = GlabErrorOptions & { retryAfterMs?: number | undefined };

export class GlabRateLimitError extends GlabError {
  readonly retryAfterMs: number | undefined;

  constructor(messageOrOpts: string | RateLimitOpts = {}, maybeOpts: RateLimitOpts = {}) {
    const opts: RateLimitOpts = typeof messageOrOpts === 'string' ? { ...maybeOpts, message: messageOrOpts } : messageOrOpts;
    super(opts.message ?? 'GitLab API 限流 (rate limit 429) — 当前请求未自动重试完成', {
      ...opts,
      code: opts.code ?? 'GITLAB_RATE_LIMITED',
      reasonCode: opts.reasonCode ?? 'gitlab_rate_limited',
      statusCode: opts.statusCode ?? 429,
      retryable: opts.retryable ?? false,
    });
    this.retryAfterMs = opts.retryAfterMs;
  }
}

export class GlabHttpError extends GlabError {
  constructor(message: string, opts: GlabErrorOptions = {}) {
    super(message, {
      ...opts,
      code: opts.code ?? 'GITLAB_API_ERROR',
      reasonCode: opts.reasonCode ?? (opts.statusCode !== undefined ? `gitlab_http_${opts.statusCode}` : 'gitlab_api_error'),
    });
  }
}

export class GlabTimeoutError extends GlabError {
  constructor(message: string, opts: GlabErrorOptions = {}) {
    super(message, {
      ...opts,
      code: opts.code ?? 'GITLAB_TIMEOUT',
      reasonCode: opts.reasonCode ?? 'gitlab_request_timeout',
      retryable: opts.retryable ?? true,
    });
  }
}

export class GlabPaginationLimitError extends GlabError {
  constructor(message: string, opts: GlabErrorOptions = {}) {
    super(message, {
      ...opts,
      code: opts.code ?? 'GITLAB_PAGINATION_LIMIT',
      reasonCode: opts.reasonCode ?? 'pagination_budget_exceeded',
      retryable: false,
    });
  }
}

export function parseHttpStatusCode(text: string): number | undefined {
  if (!text) return undefined;
  const patterns = [
    /\bHTTP\/\d(?:\.\d)?\s+(\d{3})\b/i,
    /\bHTTP\s+(\d{3})\b/i,
    /\bstatus(?:\s+code)?\s*[=:]\s*"?(\d{3})\b/i,
    /"status"\s*:\s*"?(\d{3})"?/i,
    /"code"\s*:\s*(\d{3})\b/,
  ];
  for (const re of patterns) {
    const m = re.exec(text);
    if (m) return Number(m[1]);
  }
  const bare = /\b(429|400|401|403|404|409|422|500|502|503|504)\b/.exec(text);
  return bare ? Number(bare[1]) : undefined;
}

export function parseRetryAfterMs(text: string): number | undefined {
  if (!text) return undefined;
  const m = /Retry-After\s*[:=]\s*(\d+(?:\.\d+)?)/i.exec(text) ?? /retry\s+after\s+(\d+(?:\.\d+)?)\s*(?:seconds?|s\b)/i.exec(text);
  if (m) return Math.max(0, Math.round(Number(m[1]) * 1000));
  return undefined;
}
