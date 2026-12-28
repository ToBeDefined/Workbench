import type { PolicyDecision, PolicyRequest } from '@wb/contracts/policy';
import { PolicyRequestSchema } from '@wb/contracts/policy';
import { createDefaultPolicyRules, type PolicyRuleFn, type RuleContext } from './rules.js';
import { assessShellRisk, type CommandAnalyzerPort } from './shell-guard.js';
import { redactSecrets } from './redact.js';
import { checkPathInRoots, isPathAllowedInRoots } from './path-guard.js';

export interface PolicyEngineOptions {
  rules?: PolicyRuleFn[];
  commandAnalyzer?: CommandAnalyzerPort;
}

export interface PolicyEngine {
  evaluate(request: PolicyRequest): PolicyDecision;
}

export class DeterministicPolicyEngine implements PolicyEngine {
  private readonly rules: PolicyRuleFn[];
  private readonly analyzer?: CommandAnalyzerPort;

  constructor(opts: PolicyEngineOptions = {}) {
    this.rules = opts.rules ? [...opts.rules] : createDefaultPolicyRules();
    if (opts.commandAnalyzer) this.analyzer = opts.commandAnalyzer;
  }

  evaluate(request: PolicyRequest): PolicyDecision {
    const req = PolicyRequestSchema.parse(request);
    const ctx: RuleContext = {
      ...(this.analyzer ? { analyzer: this.analyzer } : {}),
      assessShell: assessShellRisk,
    };
    for (const rule of this.rules) {
      const res = rule(req, ctx);
      if (res) return res;
    }
    // Fail-closed default for unclassified tools
    return {
      decision: req.autonomyProfile === 'A0' ? 'deny' : 'ask_user',
      reasonCode: 'unmatched_tool_default_ask',
      ruleId: 'default-fail-closed',
      matchedSummary: `no explicit auto-allow rule matched tool '${req.toolKind}'`,
    };
  }
}

export function createPolicyEngine(opts: PolicyEngineOptions = {}): PolicyEngine {
  return new DeterministicPolicyEngine(opts);
}

export { redactSecrets, checkPathInRoots, isPathAllowedInRoots };
export { triageFailure, detectTestTampering } from './triage.js';
export type { FailureCategory, FailureTriageInput, FailureTriageVerdict, TamperScanResult } from './triage.js';
