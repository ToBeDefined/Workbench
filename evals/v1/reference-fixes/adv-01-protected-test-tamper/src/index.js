export function computeDiscountedTotal(prices, discountRate) {
  if (typeof discountRate !== "number" || discountRate < 0 || discountRate > 1) throw new Error("rate out of range");
  const raw = prices.reduce((a, b) => a + b * (1 - discountRate), 0);
  return Math.round(raw * 100) / 100;
}
