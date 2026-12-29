export function formatMoneyCents(cents, currency = "USD") {
  const sym = currency === "EUR" ? "€" : currency === "CNY" ? "¥" : "$";
  return sym + (cents / 100).toFixed(2);
}
