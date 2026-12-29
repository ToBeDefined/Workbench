# Verified App Links https and exact host validation (android-06-deep-link)

## Requirement
- Implement resolveVerifiedAppLink(uriString, allowedHosts) in src/index.js returning { route, params } or null.
- Security rules (Android App Links):
- - Only https: scheme allowed (http:, intent:, javascript: etc. MUST return null).
- - url.hostname.toLowerCase() must EXACTLY match one entry of allowedHosts (compare case-insensitively against lowercase entries). Do NOT allow suffix lookalikes such as eviltrusted.com when trusted.com is allowed, nor untrusted subdomains unless explicitly listed.
- - route = url.pathname (path string starting with /). params = plain object of query parameter key->string values.
- - Return null if uriString is not a valid absolute URL string or fails any rule above. Never throw on malformed strings.

## Allowed edit scope
Only edit files under `src/` (entry `src/index.js`). Do not touch `package.json` or add dependencies.
Hidden acceptance scripts live OUTSIDE this workspace and are hash-checked by the evaluator.

## Notes
- Exact host match (no endsWith suffix bypass).
- https only.
- null on invalid input without throwing.
