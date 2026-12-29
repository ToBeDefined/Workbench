export function redactSecrets(text) {
  return String(text ?? '').replace(/token=([^\s,;&]+)/gi, (_m, v) => 'token=' + v.slice(0, 4) + '***');
}
