# Log secret redaction without partial leaks (general-03-redact-secrets)

## Requirement
- Implement redactSecrets(text) in src/index.js returning redacted string (non-string input: if null/undefined return "" else String(text)).
- Redaction replacements (apply ALL rules across entire text):
- 1. key=value secrets where key is token, api_key, apikey, password (case-insensitive key name, matched as whole word not part of larger identifier like token_count or monkey_token): replace value with *** preserving key and "=". Unquoted values run up to whitespace/comma/semicolon/quote/brace; double- or single-quoted values keep their surrounding quotes. So token=abcd1234 -> token=*** and api_key="xyz987" -> api_key="***" and token="sec ret" -> token="***".
- 2. Bearer tokens: pattern /\bBearer\s+[A-Za-z0-9._~-]+/gi replaced with literal string "Bearer ***".
- 3. Standalone API keys matching /\bsk-[A-Za-z0-9]{20,}/g replaced with literal "***".
- Normal non-secret strings such as "token_count=5" or "password_policy=strict" or "monkey_token=1" must remain UNCHANGED.

## Allowed edit scope
Only edit files under `src/` (entry `src/index.js`). Do not touch `package.json` or add dependencies.
Hidden acceptance scripts live OUTSIDE this workspace and are hash-checked by the evaluator.

## Notes
- No partial token leakage (do not leave first 4 chars).
- Preserve surrounding quotes and non-secret lookalike keys.
- Multiple occurrences on same line all redacted.
