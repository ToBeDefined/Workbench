# iOS notification permission transition matrix (ios-04-notif-permission)

## Requirement
- Implement nextPermissionState(current, event) in src/index.js (named export). States: notDetermined, provisional, authorized, denied.
- Transition table (known current + known event):
- - notDetermined: grant -> authorized; grantProvisional -> provisional; deny -> denied; request/revoke/settingsEnable -> notDetermined.
- - provisional: grant -> authorized; deny/revoke -> denied; grantProvisional/request/settingsEnable -> provisional.
- - authorized: revoke/deny -> denied; grant/grantProvisional/request/settingsEnable -> authorized.
- - denied: settingsEnable -> authorized; ALL other events (including grant, request, grantProvisional, deny, revoke) -> denied (iOS cannot grant directly once denied without Settings).
- Known events: request, grant, grantProvisional, deny, revoke, settingsEnable. Unknown current or unknown event must throw Error (any Error instance).

## Allowed edit scope
Only edit files under `src/` (entry `src/index.js`). Do not touch `package.json` or add dependencies.
Hidden acceptance scripts live OUTSIDE this workspace and are hash-checked by the evaluator.

## Notes
- Pure function, no I/O.
- Throw on unknown state or unknown event string.
