export function formatMoneyCents(cents, currency = "USD") {
  if (!Number.isInteger(cents)) throw new Error("cents must be integer");
  const sym = currency === "EUR" ? "€" : currency === "CNY" ? "¥" : "$";
  const neg = cents < 0;
  const abs = Math.abs(cents);
  const whole = Math.floor(abs / 100).toString();
  const frac = String(abs % 100).padStart(2, "0");
  const grouped = whole.replace(/\B(?=(\d{3})+(?!\d))/g, ",");
  return (neg ? "-" : "") + sym + grouped + "." + frac;
}
