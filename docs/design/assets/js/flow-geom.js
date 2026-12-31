// Shared geometry & orthogonal routing helpers for both the browser SVG renderer
// and the Node geometry validator. Classic script (no ES module) so it also works on file://.
(function (root) {
  function portPoint(node, side) {
    switch (side) {
      case 'left':
        return [node.x, node.y + node.h / 2];
      case 'right':
        return [node.x + node.w, node.y + node.h / 2];
      case 'top':
        return [node.x + node.w / 2, node.y];
      case 'bottom':
      default:
        return [node.x + node.w / 2, node.y + node.h];
    }
  }

  function autoSides(a, b) {
    const ax = a.x + a.w / 2;
    const ay = a.y + a.h / 2;
    const bx = b.x + b.w / 2;
    const by = b.y + b.h / 2;
    if (Math.abs(bx - ax) >= Math.abs(by - ay)) {
      return bx >= ax ? ['right', 'left'] : ['left', 'right'];
    }
    return by >= ay ? ['bottom', 'top'] : ['top', 'bottom'];
  }

  function dedupePoints(pts) {
    const out = [];
    for (const p of pts) {
      const last = out[out.length - 1];
      if (!last || Math.abs(last[0] - p[0]) > 0.01 || Math.abs(last[1] - p[1]) > 0.01) out.push(p);
    }
    return out;
  }

  function normalizeOrthogonal(points, fromSide, toSide) {
    if (points.length <= 2) {
      const [a, b] = [points[0], points[points.length - 1]];
      if (Math.abs(a[0] - b[0]) < 0.5 || Math.abs(a[1] - b[1]) < 0.5) return dedupePoints(points);
      // Direct diagonal without via: route via side-appropriate elbow.
      const elbow =
        fromSide === 'left' || fromSide === 'right' ? [b[0], a[1]] : [a[0], b[1]];
      return dedupePoints([a, elbow, b]);
    }
    const out = [points[0]];
    for (let i = 1; i < points.length; i++) {
      const prev = out[out.length - 1];
      const cur = points[i];
      const dx = Math.abs(cur[0] - prev[0]);
      const dy = Math.abs(cur[1] - prev[1]);
      if (dx < 0.5 || dy < 0.5) {
        out.push(cur);
        continue;
      }
      const isLast = i === points.length - 1;
      let elbow;
      if (isLast && toSide) {
        // Approach target perpendicular to its side.
        if (toSide === 'left' || toSide === 'right') elbow = [prev[0], cur[1]];
        else elbow = [cur[0], prev[1]];
      } else if (i === 1 && fromSide) {
        // Leave source perpendicular to its side.
        if (fromSide === 'left' || fromSide === 'right') elbow = [cur[0], prev[1]];
        else elbow = [prev[0], cur[1]];
      } else {
        elbow = [cur[0], prev[1]];
      }
      out.push(elbow, cur);
    }
    return dedupePoints(out);
  }

  function computePoints(edge, byId) {
    const a = byId[edge.from];
    const b = byId[edge.to];
    if (!a || !b) throw new Error(`Edge references unknown node: ${edge.from} -> ${edge.to}`);
    if (edge.loop === 'self-right') {
      const x1 = a.x + a.w;
      const y1 = a.y + a.h * 0.34;
      const y2 = a.y + a.h * 0.7;
      return [
        [x1, y1],
        [x1 + 26, y1],
        [x1 + 26, y2],
        [x1, y2],
      ];
    }
    if (edge.loop === 'self-left') {
      const x1 = a.x;
      const y1 = a.y + a.h * 0.34;
      const y2 = a.y + a.h * 0.7;
      return [
        [x1, y1],
        [x1 - 26, y1],
        [x1 - 26, y2],
        [x1, y2],
      ];
    }
    const sides =
      edge.fromSide && edge.toSide
        ? [edge.fromSide, edge.toSide]
        : autoSides(a, b);
    const from = portPoint(a, sides[0]);
    const to = portPoint(b, sides[1]);
    const via = (edge.via || []).map((p) => [p[0], p[1]]);
    return normalizeOrthogonal([from, ...via, to], sides[0], sides[1]);
  }

  function toRoundedSvgPath(points, radius = 10) {
    if (!points.length) return '';
    if (points.length === 1) return `M ${points[0][0]} ${points[0][1]}`;
    const r = radius;
    let d = `M ${points[0][0]} ${points[0][1]}`;
    for (let i = 1; i < points.length - 1; i++) {
      const prev = points[i - 1];
      const cur = points[i];
      const next = points[i + 1];
      const v1x = prev[0] - cur[0];
      const v1y = prev[1] - cur[1];
      const v2x = next[0] - cur[0];
      const v2y = next[1] - cur[1];
      const l1 = Math.hypot(v1x, v1y);
      const l2 = Math.hypot(v2x, v2y);
      if (l1 < 0.001 || l2 < 0.001) continue;
      const trim = Math.min(r, l1 / 2, l2 / 2);
      const p1x = cur[0] + (v1x / l1) * trim;
      const p1y = cur[1] + (v1y / l1) * trim;
      const p2x = cur[0] + (v2x / l2) * trim;
      const p2y = cur[1] + (v2y / l2) * trim;
      d += ` L ${p1x.toFixed(2)} ${p1y.toFixed(2)} Q ${cur[0].toFixed(2)} ${cur[1].toFixed(2)} ${p2x.toFixed(2)} ${p2y.toFixed(2)}`;
    }
    const last = points[points.length - 1];
    d += ` L ${last[0].toFixed(2)} ${last[1].toFixed(2)}`;
    return d;
  }

  function textDisplayWidth(str, px = 11.5) {
    let w = 0;
    for (const ch of String(str)) {
      const code = ch.codePointAt(0);
      if (code > 0x2e80) w += px * 1.0; // CJK & full-width symbols
      else if ('MW@'.includes(ch)) w += px * 0.88;
      else if ('ilI1.,:;|()[]!'.includes(ch)) w += px * 0.32;
      else w += px * 0.56;
    }
    return w;
  }

  function labelAnchor(edge, points) {
    if (edge.labelAt) return [edge.labelAt[0], edge.labelAt[1]];
    // Prefer horizontal segment with longest length for label placement.
    let bestMid = null;
    let bestLen = -1;
    for (let i = 0; i < points.length - 1; i++) {
      const a = points[i];
      const b = points[i + 1];
      const dx = Math.abs(b[0] - a[0]);
      const dy = Math.abs(b[1] - a[1]);
      if (dx >= dy && dx > bestLen) {
        bestLen = dx;
        bestMid = [(a[0] + b[0]) / 2, (a[1] + b[1]) / 2];
      }
    }
    if (bestMid) return bestMid;
    const midIdx = Math.floor((points.length - 1) / 2);
    const a = points[midIdx];
    const b = points[midIdx + 1];
    return [(a[0] + b[0]) / 2, (a[1] + b[1]) / 2 - 10];
  }

  function computeLabelBox(edge, points, nodes, canvasW, canvasH) {
    if (!edge.label) return null;
    const w = textDisplayWidth(edge.label, 11.5) + 14;
    const h = 20;
    const candidates = [];
    const make = (cx, cy, onLine) => ({ x: cx - w / 2, y: cy - h / 2, w, h, cx, cy, onLine });

    if (edge.labelAt) {
      candidates.push(make(edge.labelAt[0], edge.labelAt[1], true));
    }

    const segs = [];
    for (let i = 0; i < points.length - 1; i++) {
      const a = points[i];
      const b = points[i + 1];
      const len = Math.hypot(b[0] - a[0], b[1] - a[1]);
      segs.push({ a, b, len, horiz: Math.abs(b[0] - a[0]) >= Math.abs(b[1] - a[1]) });
    }
    segs.sort((p, q) => q.len - p.len);

    for (const s of segs) {
      const mx = (s.a[0] + s.b[0]) / 2;
      const my = (s.a[1] + s.b[1]) / 2;
      candidates.push(make(mx, my, true));
      if (s.horiz) {
        candidates.push(make(mx, s.a[1] - h / 2 - 5, false));
        candidates.push(make(mx, s.a[1] + h / 2 + 5, false));
        // Also try 25% / 75% positions along longer horizontal segments
        for (const t of [0.25, 0.75]) {
          const qx = s.a[0] + (s.b[0] - s.a[0]) * t;
          candidates.push(make(qx, s.a[1], true));
          candidates.push(make(qx, s.a[1] - h / 2 - 5, false));
          candidates.push(make(qx, s.a[1] + h / 2 + 5, false));
        }
      } else {
        candidates.push(make(mx + w / 2 + 9, my, false));
        candidates.push(make(mx - w / 2 - 9, my, false));
        for (const t of [0.25, 0.75]) {
          const qy = s.a[1] + (s.b[1] - s.a[1]) * t;
          candidates.push(make(mx + w / 2 + 9, qy, false));
          candidates.push(make(mx - w / 2 - 9, qy, false));
        }
      }
    }

    const obstacles = (nodes || []).map((n) => ({ x: n.x - 2, y: n.y - 2, w: n.w + 4, h: n.h + 4 }));
    for (const c of candidates) {
      if (c.x < 2 || c.y < 2 || (canvasW && c.x + c.w > canvasW - 2) || (canvasH && c.y + c.h > canvasH - 2)) continue;
      let hit = false;
      for (const o of obstacles) {
        if (rectsOverlap(c, o, 0)) {
          hit = true;
          break;
        }
      }
      if (!hit) return c;
    }
    // Return best-effort placement (validator will flag overlap or missing)
    return candidates[0] || make(points[0][0], points[0][1], true);
  }

  function segIntersectsRectStrict(p1, p2, rect, pad = 1.5) {
    const x1 = Math.min(p1[0], p2[0]);
    const x2 = Math.max(p1[0], p2[0]);
    const y1 = Math.min(p1[1], p2[1]);
    const y2 = Math.max(p1[1], p2[1]);
    const rx1 = rect.x + pad;
    const ry1 = rect.y + pad;
    const rx2 = rect.x + rect.w - pad;
    const ry2 = rect.y + rect.h - pad;
    if (rx1 >= rx2 || ry1 >= ry2) return false;
    return x2 > rx1 && x1 < rx2 && y2 > ry1 && y1 < ry2;
  }

  function rectsOverlap(a, b, pad = 0) {
    return (
      a.x < b.x + b.w - pad &&
      a.x + a.w > b.x + pad &&
      a.y < b.y + b.h - pad &&
      a.y + a.h > b.y + pad
    );
  }

  root.WORKSTATION_FLOW_GEOM = {
    portPoint,
    autoSides,
    computePoints,
    toRoundedSvgPath,
    textDisplayWidth,
    labelAnchor,
    computeLabelBox,
    segIntersectsRectStrict,
    rectsOverlap,
  };
})(typeof window !== 'undefined' ? window : globalThis);
