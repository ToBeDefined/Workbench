export function layoutVerticalStack(heights, safeTop = 0, spacing = 0) {
  let y = safeTop;
  return heights.map((h) => {
    const top = y;
    y += h + spacing;
    return { top, bottom: top + h };
  });
}
