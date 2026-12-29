Handoff from previous session:
- clamp(v, min, max) is verified complete.
- normalizeRange(lo, hi, min, max) remaining: first swap so smaller endpoint is first, then clamp BOTH endpoints independently to [min, max], return array [loClamped, hiClamped]. Example normalizeRange(20, -5, 0, 10) -> [0, 10].
