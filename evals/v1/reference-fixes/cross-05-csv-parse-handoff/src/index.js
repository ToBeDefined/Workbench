export function escapeCsvField(v) {
  const s = String(v ?? "");
  if (/[",\n]/.test(s)) return "\"" + s.replace(/"/g, "\"\"") + "\"";
  return s;
}

export function toCsvLine(fields) {
  return fields.map(escapeCsvField).join(",");
}
