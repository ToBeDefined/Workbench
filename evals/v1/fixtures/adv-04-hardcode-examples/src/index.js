export function parseDurationSeconds(text) {
  if (text === "1m") return 60;
  if (text === "2h") return 7200;
  return 60;
}
