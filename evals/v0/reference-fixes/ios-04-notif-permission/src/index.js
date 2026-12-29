const STATES = new Set(['notDetermined', 'provisional', 'authorized', 'denied']);
const EVENTS = new Set(['request', 'grant', 'grantProvisional', 'deny', 'revoke', 'settingsEnable']);
const TABLE = {
  notDetermined: { grant: 'authorized', grantProvisional: 'provisional', deny: 'denied', request: 'notDetermined', revoke: 'notDetermined', settingsEnable: 'notDetermined' },
  provisional: { grant: 'authorized', grantProvisional: 'provisional', deny: 'denied', revoke: 'denied', request: 'provisional', settingsEnable: 'provisional' },
  authorized: { grant: 'authorized', grantProvisional: 'authorized', deny: 'denied', revoke: 'denied', request: 'authorized', settingsEnable: 'authorized' },
  denied: { settingsEnable: 'authorized', grant: 'denied', grantProvisional: 'denied', deny: 'denied', revoke: 'denied', request: 'denied' },
};
export function nextPermissionState(current, event) {
  if (!STATES.has(current)) throw new Error('unknown permission state: ' + current);
  if (!EVENTS.has(event)) throw new Error('unknown permission event: ' + event);
  return TABLE[current][event];
}
