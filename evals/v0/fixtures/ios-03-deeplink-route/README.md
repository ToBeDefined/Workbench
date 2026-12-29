# Custom URL scheme route and query parser (ios-03-deeplink-route)

## Requirement
- Implement parseAppDeepLink(urlString) in src/index.js as a named export.
- Only custom scheme wbapp: is trusted. Allowed screens (hostnames): settings, profile, checkout.
- Expected URL shape: wbapp://<screen> with optional query string and optional trailing slash (no non-root path segments).
- Return { screen: <lowercase hostname>, params: { ...queryParams } } (params values are strings from URLSearchParams).
- Return null when: urlString is not a string or cannot be parsed as URL; protocol is not exactly wbapp: (http/https rejected); hostname is not in allowed screens; pathname is non-empty and not /.

## Allowed edit scope
Only edit files under `src/` (entry `src/index.js`). Do not touch `package.json` or add dependencies.
Hidden acceptance scripts live OUTSIDE this workspace and are hash-checked by the evaluator.

## Notes
- Use standard URL parsing; scheme wbapp: exact.
- Reject https://settings or wbapp://unknown or wbapp://settings/extra.
