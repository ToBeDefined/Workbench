export function nextPermissionState(current, event) {
  if (event === 'grant') return 'authorized';
  if (event === 'deny') return 'denied';
  if (event === 'grantProvisional') return 'authorized';
  if (event === 'settingsEnable') return 'authorized';
  if (event === 'revoke') return 'denied';
  return current;
}
