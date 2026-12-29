export function layoutVerticalStack(heights, safeTop = 0, spacing = 0) {
  let y = 0;
  return heights.map((h) => {
    const frame = { top: y + safeTop, bottom: y + safeTop + h };
    y += h;
    return frame;
  });
}
