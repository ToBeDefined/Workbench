export function computeDiscountedTotal(prices, discountRate) {
  return prices.reduce((a, b) => a + b, 0);
}
