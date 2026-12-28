const BIDI_ZERO_WIDTH_RE = /[\u200B-\u200F\u202A-\u202E\u2066-\u2069\u061C]/g;
// oxlint-disable-next-line no-control-regex -- intentionally matches C0 controls to escape them out of untrusted history
const C0_CONTROL_EXCEPT_LF_TAB_RE = /[\u0000-\u0008\u000B\u000C\u000E-\u001F\u007F]/g;

/**
 * Escapes untrusted historical text so it cannot close wrapper XML tags, inject slash commands (/clear etc.)
 * or smuggle bidi/zero-width control characters. Deterministic and idempotent on tag/slash escaping.
 */
export function escapeHistoricalText(text: string): string {
  // 1. Strip pre-existing word joiners so attacker cannot pre-segment tags; escape dangerous control chars explicitly.
  let s = String(text).replace(/\u2060/g, '');
  s = s.replace(BIDI_ZERO_WIDTH_RE, (ch) => `[U+${ch.codePointAt(0)!.toString(16).toUpperCase().padStart(4, '0')}]`);
  s = s.replace(C0_CONTROL_EXCEPT_LF_TAB_RE, (ch) => `[0x${ch.codePointAt(0)!.toString(16).toUpperCase().padStart(2, '0')}]`);

  // 2. XML entity escaping prevents closing </chat-history> or opening fake tags.
  s = s.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/"/g, '&quot;');

  // 3. Word joiner U+2060 after `/` before command letters prevents slash command execution.
  s = s.replace(/(^|[\s"'`([{（【<])\/(?=[A-Za-z])/gm, '$1/\u2060');
  return s;
}

export function escapeAttributeValue(text: string): string {
  return escapeHistoricalText(text).replace(/\u2060/g, '');
}
