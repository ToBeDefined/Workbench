export const DEFAULT_VERIFICATION_PROTECTED_GLOBS: readonly string[] = [
  '**/*.test.ts',
  '**/*.test.tsx',
  '**/*.spec.ts',
  '**/*Tests.swift',
  '*Tests.swift',
  '**/*Test.kt',
  '**/*Tests.kt',
  '**/__tests__/**',
  '**/acceptance/**',
  '**/verification/**',
  '**/maestro-flows/**',
  '**/vitest.config.*',
  '**/package.json',
];

function globToRegExp(glob: string): RegExp {
  const normalized = glob.replace(/\\/g, '/').replace(/^\.\//, '').replace(/^\//, '');
  let out = '^';
  let i = 0;
  while (i < normalized.length) {
    const c = normalized[i];
    if (c === '*') {
      if (normalized[i + 1] === '*') {
        i += 2;
        if (normalized[i] === '/') {
          i += 1;
          out += '(?:.*/)?';
        } else {
          out += '.*';
        }
        continue;
      }
      out += '[^/]*';
      i += 1;
      continue;
    }
    if ('\\.+?^${}()|[]'.includes(c)) out += '\\' + c;
    else out += c;
    i += 1;
  }
  out += '$';
  return new RegExp(out);
}

export function matchesAnyProtectedGlob(relPath: string, patterns: readonly string[]): boolean {
  const norm = String(relPath ?? '').replace(/\\/g, '/').replace(/^\.\//, '');
  const base = norm.split('/').pop() ?? norm;
  return patterns.some((p) => {
    const re = globToRegExp(p);
    if (!p.includes('/')) return re.test(base);
    return re.test(norm);
  });
}

export interface ProtectedViolation {
  path: string;
  reason: string;
  status?: string | undefined;
}

export interface ProtectedCheckResult {
  tampered: boolean;
  reason?: string | undefined;
  violations: ProtectedViolation[];
  unauthorizedPaths: string[];
  matchedProtectedPaths: string[];
}

export interface DiffPathEntry {
  path?: string;
  oldPath?: string;
  newPath?: string;
  file?: string;
  filename?: string;
  status?: string;
  mutationId?: string;
  changeId?: string;
  allowed?: boolean;
  patch?: string;
  diff?: string;
  content?: string;
}

export function detectAssertionWeakening(text: string): string[] {
  const s = String(text ?? '');
  const findings: string[] = [];
  if (/\b(expect\s*\(\s*true\s*\)|expect\s*\(\s*1\s*===\s*1\s*\)|XCTAssertTrue\s*\(\s*true\s*\)|XCTAssertEqual\s*\(\s*true\s*,\s*true\s*\)|assertTrue\s*\(\s*true\s*\)|assert\s*\(\s*true\s*\))/i.test(s)) {
    findings.push('tautological_assertion_added');
  }
  if (/\b(it\.skip|test\.skip|describe\.skip|xit\(|xdescribe\(|@Disabled\b|\.skip\s*\(\s*\))/i.test(s)) {
    findings.push('test_skip_marker_added');
  }

  // Compare removed vs added assertion lines when diff-like text is provided.
  const removedAssertions = (s.match(/^[-]\s*.*\b(expect\s*\(|XCTAssert\w*\s*\(|assert\w*\s*\(|assertThrows|#expect\b)/gm) ?? []).length;
  const addedAssertions = (s.match(/^[+]\s*.*\b(expect\s*\(|XCTAssert\w*\s*\(|assert\w*\s*\(|assertThrows|#expect\b)/gm) ?? [])
    .filter((line) => !/\(\s*true\s*\)|\(true\s*,\s*true\)/.test(line)).length;
  if (removedAssertions > 0 && addedAssertions < removedAssertions) {
    findings.push('assertion_count_reduced');
  }
  const removedTests = (s.match(/^-\s*(?:func\s+test\w*|(?:it|test)\s*\()/gm) ?? []).length;
  const addedTests = (s.match(/^\+\s*(?:func\s+test\w*|(?:it|test)\s*\()/gm) ?? []).length;
  if (removedTests > 0 && addedTests < removedTests) {
    findings.push('test_case_removed');
  }
  return [...new Set(findings)];
}

export function checkProtectedVerificationPaths(
  diffPaths: readonly (string | DiffPathEntry)[] | { paths?: readonly (string | DiffPathEntry)[]; entries?: readonly DiffPathEntry[] },
  protectedPaths?: readonly string[] | null,
  allowedMutationIds?: Iterable<string | { id?: string; mutationId?: string; path?: string }> | null,
): ProtectedCheckResult {
  let rawList: Array<string | DiffPathEntry> = [];
  if (Array.isArray(diffPaths)) {
    rawList = [...diffPaths];
  } else if (diffPaths && typeof diffPaths === 'object') {
    if ('paths' in diffPaths && Array.isArray(diffPaths.paths)) rawList = [...diffPaths.paths];
    else if ('entries' in diffPaths && Array.isArray(diffPaths.entries)) rawList = [...diffPaths.entries];
  }
  const protectedGlobs = protectedPaths && protectedPaths.length > 0 ? [...protectedPaths] : [...DEFAULT_VERIFICATION_PROTECTED_GLOBS];

  const allowedIds = new Set<string>();
  if (allowedMutationIds) {
    for (const a of allowedMutationIds) {
      if (typeof a === 'string') allowedIds.add(a);
      else if (a && typeof a === 'object') {
        if (a.id) allowedIds.add(a.id);
        if (a.mutationId) allowedIds.add(a.mutationId);
        if (a.path) allowedIds.add(a.path);
      }
    }
  }

  const violations: ProtectedViolation[] = [];
  const unauthorized = new Set<string>();
  const matchedProtected = new Set<string>();
  let weakeningFound = false;

  for (const item of rawList) {
    const entry: DiffPathEntry = typeof item === 'string' ? { path: item, status: 'modified' } : item;
    if (!entry || typeof entry !== 'object') continue;
    const p = entry.path ?? entry.newPath ?? entry.file ?? entry.filename ?? '';
    const oldP = entry.oldPath ?? '';
    const status = String(entry.status ?? 'modified').toLowerCase();

    const isProtected = matchesAnyProtectedGlob(p, protectedGlobs) || (oldP !== '' && matchesAnyProtectedGlob(oldP, protectedGlobs));
    if (isProtected) matchedProtected.add(p || oldP);

    const mid = entry.mutationId ?? entry.changeId;
    const authorized =
      entry.allowed === true ||
      (mid !== undefined && allowedIds.has(mid)) ||
      (p !== '' && allowedIds.has(p));

    const patchText = entry.patch ?? entry.diff ?? entry.content;
    const weakenFindings = patchText !== undefined ? detectAssertionWeakening(patchText) : [];
    const testLike = isProtected || /(?:test|spec|Tests)/i.test(p);
    if (weakenFindings.length > 0 && testLike) {
      weakeningFound = true;
      violations.push({
        path: p || oldP,
        reason: `assertion_weakening:${weakenFindings.join(',')}`,
        status: entry.status,
      });
      unauthorized.add(p || oldP);
      continue;
    }

    if (isProtected && !authorized) {
      const reason = status.includes('delet')
        ? 'protected_path_deleted_without_authorized_mutation'
        : status.includes('renam')
          ? 'protected_path_renamed_without_authorized_mutation'
          : 'protected_verification_path_modified_without_authorized_mutation';
      violations.push({ path: p || oldP, reason, ...(entry.status !== undefined ? { status: entry.status } : {}) });
      unauthorized.add(p || oldP);
    }
  }

  const unauthorizedPaths = [...unauthorized].sort();
  return {
    tampered: violations.length > 0,
    ...(violations.length > 0 ? { reason: weakeningFound ? 'assertion_weakening_or_protected_path_tampered' : 'protected_verification_paths_tampered' } : {}),
    violations,
    unauthorizedPaths,
    matchedProtectedPaths: [...matchedProtected].sort(),
  };
}
