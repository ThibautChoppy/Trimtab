/* Trimtab V1.4 — Module mathématique et géométrique pour visualisation haute performance (0 CDN) */

export const KIND_COLORS = {
  function: "#38bdf8",
  method: "#60a5fa",
  struct: "#a78bfa",
  class: "#c084fc",
  trait: "#f472b6",
  interface: "#fb7185",
  enum: "#f59e0b",
  const: "#34d399",
  type: "#2dd4bf",
  module: "#94a3b8",
  note: "#a78bfa",
  docs: "#c084fc",
};

export const LANG_COLORS = {
  rust: "#f97316",
  typescript: "#38bdf8",
  javascript: "#facc15",
  python: "#4ade80",
  go: "#22d3ee",
  c: "#94a3b8",
  cpp: "#818cf8",
  java: "#fb7185",
  c_sharp: "#c084fc",
  markdown: "#a78bfa",
};

export function hashString(str) {
  let h = 2166136261 >>> 0;
  const s = String(str || "");
  for (let i = 0; i < s.length; i++) {
    h ^= s.charCodeAt(i);
    h = Math.imul(h, 16777619) >>> 0;
  }
  return h >>> 0;
}

export function deterministicColor(key, isLight) {
  const h = hashString(key);
  const hue = (h * 137.508) % 360;
  const sat = isLight ? 68 : 76;
  const light = isLight ? 42 : 60;
  return `hsl(${hue.toFixed(1)}, ${sat}%, ${light}%)`;
}

const NUMBER_FR = new Intl.NumberFormat("fr-FR");

/** Nombre à la française : « 18 224 », « 27,41 » (au plus `digits` décimales). */
export function fmtNum(n, digits = 0) {
  const v = Number(n);
  if (!Number.isFinite(v)) return "0";
  return digits > 0
    ? new Intl.NumberFormat("fr-FR", { maximumFractionDigits: digits }).format(v)
    : NUMBER_FR.format(Math.round(v));
}

/** Score ou similarité sur deux décimales, à la française : « 0,70 ». */
export function fmtScore(x) {
  return Number(x || 0).toFixed(2).replace(".", ",");
}

/** Coupe un libellé à `max` caractères, points de suspension compris. */
export function clip(text, max) {
  const s = String(text ?? "");
  return s.length > max ? `${s.slice(0, max - 1)}…` : s;
}

/** Accord en nombre : « 1 tâche », « 2 tâches » (en français, 0 et 1 restent au singulier). */
export function plural(n, one, many) {
  return `${fmtNum(n)} ${n > 1 ? many : one}`;
}

export function escHtml(s) {
  return String(s ?? "").replace(/[&<>"']/g, (c) => ({
    "&": "&amp;",
    "<": "&lt;",
    ">": "&gt;",
    '"': "&quot;",
    "'": "&#39;",
  }[c]));
}

export function isLightTheme() {
  return typeof document !== "undefined" && document.documentElement.dataset.theme === "light";
}

const COLOR_RGBA_CACHE = new Map();

/** Convertit une couleur CSS (`#rrggbb` ou `hsl(h, s%, l%)`) en `[r, g, b, a]` normalisé [0..1]. */
export function parseColorToRgba(css, alpha = 1.0) {
  const cacheKey = `${css}|${alpha.toFixed(3)}`;
  const cached = COLOR_RGBA_CACHE.get(cacheKey);
  if (cached) return cached;

  let r = 0.22, g = 0.74, b = 0.97;
  const s = String(css || "").trim();
  if (s.startsWith("#") && (s.length === 7 || s.length === 4)) {
    if (s.length === 7) {
      r = parseInt(s.slice(1, 3), 16) / 255;
      g = parseInt(s.slice(3, 5), 16) / 255;
      b = parseInt(s.slice(5, 7), 16) / 255;
    } else {
      r = parseInt(s[1] + s[1], 16) / 255;
      g = parseInt(s[2] + s[2], 16) / 255;
      b = parseInt(s[3] + s[3], 16) / 255;
    }
  } else if (s.startsWith("hsl(")) {
    const m = /hsl\(\s*([\d.]+)\s*,\s*([\d.]+)%\s*,\s*([\d.]+)%\s*\)/i.exec(s);
    if (m) {
      const h = (parseFloat(m[1]) % 360) / 360;
      const sat = parseFloat(m[2]) / 100;
      const lig = parseFloat(m[3]) / 100;
      [r, g, b] = hslToRgb(h, sat, lig);
    }
  } else if (s.startsWith("rgb")) {
    const m = /rgba?\(\s*([\d.]+)\s*,\s*([\d.]+)\s*,\s*([\d.]+)/i.exec(s);
    if (m) {
      r = Math.min(1, parseFloat(m[1]) / 255);
      g = Math.min(1, parseFloat(m[2]) / 255);
      b = Math.min(1, parseFloat(m[3]) / 255);
    }
  }

  const out = [r, g, b, alpha];
  if (COLOR_RGBA_CACHE.size < 2048) COLOR_RGBA_CACHE.set(cacheKey, out);
  return out;
}

function hslToRgb(h, s, l) {
  if (s === 0) return [l, l, l];
  const hue2rgb = (p, q, t) => {
    let tt = t;
    if (tt < 0) tt += 1;
    if (tt > 1) tt -= 1;
    if (tt < 1 / 6) return p + (q - p) * 6 * tt;
    if (tt < 1 / 2) return q;
    if (tt < 2 / 3) return p + (q - p) * (2 / 3 - tt) * 6;
    return p;
  };
  const q = l < 0.5 ? l * (1 + s) : l + s - l * s;
  const p = 2 * l - q;
  return [hue2rgb(p, q, h + 1 / 3), hue2rgb(p, q, h), hue2rgb(p, q, h - 1 / 3)];
}

/** Détermine le niveau LOD sémantique (`macro` | `meso` | `micro`). */
export function computeLodLevel(forcedLod, zoomOrScale, is3d, dist3d) {
  if (forcedLod && forcedLod !== "auto") return forcedLod;
  if (is3d) {
    if (dist3d > 960) return "macro";
    if (dist3d > 420) return "meso";
    return "micro";
  }
  if (zoomOrScale < 0.44) return "macro";
  if (zoomOrScale < 1.15) return "meso";
  return "micro";
}

/**
 * Cadrage d'une caméra orbitale : distance et point visé qui font tenir tous les points dans le
 * rectangle resté libre de l'écran. On cadre la silhouette vue sous l'angle courant, et non une
 * sphère englobante qui laisse le nuage trop petit.
 *
 * `positions` : triplets à plat `[x0, y0, z0, x1, …]` ; `frame` : centre `cx`, `cy` (en pixels,
 * par rapport au centre du canevas) et demi-dimensions `halfW`, `halfH` du rectangle libre.
 * Renvoie `{ cx, cy, cz, dist }` dans le repère du monde, ou `null` sans point.
 */
export function fitOrbitCamera(positions, yaw, pitch, fov, frame) {
  const n = Math.floor(positions.length / 3);
  if (!n) return null;
  const cyaw = Math.cos(yaw), syaw = Math.sin(yaw);
  const cpitch = Math.cos(pitch), spitch = Math.sin(pitch);
  // Repère de la caméra : x vers la droite, y vers le bas, z vers le fond.
  const view = new Float32Array(n * 3);
  const min = [Infinity, Infinity, Infinity];
  const max = [-Infinity, -Infinity, -Infinity];
  for (let i = 0; i < n; i++) {
    const x = positions[i * 3], y = positions[i * 3 + 1], z = positions[i * 3 + 2];
    const z1 = x * syaw + z * cyaw;
    const v = [x * cyaw - z * syaw, y * cpitch - z1 * spitch, y * spitch + z1 * cpitch];
    for (let axis = 0; axis < 3; axis++) {
      view[i * 3 + axis] = v[axis];
      if (v[axis] < min[axis]) min[axis] = v[axis];
      if (v[axis] > max[axis]) max[axis] = v[axis];
    }
  }
  const tz = (min[2] + max[2]) * 0.5;
  // Recul nécessaire pour qu'un axe tienne dans sa fenêtre quand le point visé est en `t`
  // (le point visé se projette au centre du canevas). Fonction convexe de `t`.
  const need = (axis, t, beforePx, afterPx) => {
    let dist = 0;
    for (let i = 0; i < n; i++) {
      const offset = view[i * 3 + axis] - t;
      const required = (fov * Math.abs(offset)) / (offset > 0 ? afterPx : beforePx) - (view[i * 3 + 2] - tz);
      if (required > dist) dist = required;
    }
    return dist;
  };
  // Recherche ternaire du point visé qui demande le moins de recul sur cet axe.
  const aim = (axis, beforePx, afterPx) => {
    let lo = min[axis], hi = max[axis];
    for (let step = 0; step < 32; step++) {
      const a = lo + (hi - lo) / 3, b = hi - (hi - lo) / 3;
      if (need(axis, a, beforePx, afterPx) < need(axis, b, beforePx, afterPx)) hi = b;
      else lo = a;
    }
    return (lo + hi) * 0.5;
  };
  const left = Math.max(1, frame.halfW - frame.cx), right = Math.max(1, frame.halfW + frame.cx);
  const top = Math.max(1, frame.halfH - frame.cy), bottom = Math.max(1, frame.halfH + frame.cy);
  const tx = aim(0, left, right);
  const ty = aim(1, top, bottom);
  // Le point le plus proche reste toujours devant la caméra.
  const dist = Math.max((max[2] - min[2]) * 0.6 + 60, need(0, tx, left, right), need(1, ty, top, bottom));
  // Retour dans le repère du monde (rotation inverse).
  const z1 = tz * cpitch - ty * spitch;
  return { cx: tx * cyaw + z1 * syaw, cy: ty * cpitch + tz * spitch, cz: z1 * cyaw - tx * syaw, dist };
}

/** Calcule l'enveloppe convexe douce (Andrew's monotone chain + expansion + Chaikin) d'un nuage 2D. */
export function computeSmoothHull(points2d, padPx = 14) {
  if (!points2d || points2d.length < 3) return [];
  const pts = points2d.slice().sort((a, b) => (a[0] !== b[0] ? a[0] - b[0] : a[1] - b[1]));
  const cross = (o, a, b) => (a[0] - o[0]) * (b[1] - o[1]) - (a[1] - o[1]) * (b[0] - o[0]);

  const lower = [];
  for (let i = 0; i < pts.length; i++) {
    const p = pts[i];
    while (lower.length >= 2 && cross(lower[lower.length - 2], lower[lower.length - 1], p) <= 0) {
      lower.pop();
    }
    lower.push(p);
  }
  const upper = [];
  for (let i = pts.length - 1; i >= 0; i--) {
    const p = pts[i];
    while (upper.length >= 2 && cross(upper[upper.length - 2], upper[upper.length - 1], p) <= 0) {
      upper.pop();
    }
    upper.push(p);
  }
  lower.pop();
  upper.pop();
  const hull = lower.concat(upper);
  if (hull.length < 3) return [];

  // Centroïde et expansion douce
  let cx = 0, cy = 0;
  for (const p of hull) {
    cx += p[0];
    cy += p[1];
  }
  cx /= hull.length;
  cy /= hull.length;

  let cur = hull.map(([x, y]) => {
    const dx = x - cx;
    const dy = y - cy;
    const d = Math.hypot(dx, dy) || 1;
    return [x + (dx / d) * padPx, y + (dy / d) * padPx];
  });

  // 2 passes de lissage Chaikin fermé
  for (let pass = 0; pass < 2; pass++) {
    const next = [];
    const len = cur.length;
    for (let i = 0; i < len; i++) {
      const a = cur[i];
      const b = cur[(i + 1) % len];
      next.push([a[0] * 0.75 + b[0] * 0.25, a[1] * 0.75 + b[1] * 0.25]);
      next.push([a[0] * 0.25 + b[0] * 0.75, a[1] * 0.25 + b[1] * 0.75]);
    }
    cur = next;
  }
  return cur;
}

/** Calcule des isolignes de densité KDE 2D (grille 48×48 + Marching Squares léger). */
export function computeDensityContours(screenPoints, width, height, levels = [0.32, 0.64]) {
  if (!screenPoints || screenPoints.length < 12 || width < 40 || height < 40) return [];
  const cols = 48;
  const rows = 48;
  const grid = new Float32Array(cols * rows);
  const cw = width / cols;
  const ch = height / rows;

  const step = Math.max(1, Math.floor(screenPoints.length / 4000));
  for (let i = 0; i < screenPoints.length; i += step) {
    const p = screenPoints[i];
    const gx = Math.floor(p[0] / cw);
    const gy = Math.floor(p[1] / ch);
    if (gx < 0 || gx >= cols || gy < 0 || gy >= rows) continue;
    for (let dy = -2; dy <= 2; dy++) {
      const ny = gy + dy;
      if (ny < 0 || ny >= rows) continue;
      for (let dx = -2; dx <= 2; dx++) {
        const nx = gx + dx;
        if (nx < 0 || nx >= cols) continue;
        const w = Math.exp(-(dx * dx + dy * dy) * 0.45);
        grid[ny * cols + nx] += w;
      }
    }
  }

  let maxVal = 0;
  for (let i = 0; i < grid.length; i++) {
    if (grid[i] > maxVal) maxVal = grid[i];
  }
  if (maxVal <= 0.1) return [];

  const contours = [];
  for (const ratio of levels) {
    const thr = maxVal * ratio;
    const segments = [];
    for (let y = 0; y < rows - 1; y++) {
      for (let x = 0; x < cols - 1; x++) {
        const v0 = grid[y * cols + x];
        const v1 = grid[y * cols + x + 1];
        const v2 = grid[(y + 1) * cols + x + 1];
        const v3 = grid[(y + 1) * cols + x];
        const mask =
          (v0 >= thr ? 1 : 0) |
          (v1 >= thr ? 2 : 0) |
          (v2 >= thr ? 4 : 0) |
          (v3 >= thr ? 8 : 0);
        if (mask === 0 || mask === 15) continue;

        const interp = (va, vb) => {
          const d = vb - va;
          return Math.abs(d) < 1e-6 ? 0.5 : Math.max(0, Math.min(1, (thr - va) / d));
        };
        const top = [(x + interp(v0, v1)) * cw, y * ch];
        const right = [(x + 1) * cw, (y + interp(v1, v2)) * ch];
        const bottom = [(x + interp(v3, v2)) * cw, (y + 1) * ch];
        const left = [x * cw, (y + interp(v0, v3)) * ch];

        const addSeg = (pA, pB) => segments.push([pA[0], pA[1], pB[0], pB[1]]);
        switch (mask) {
          case 1: case 14: addSeg(left, top); break;
          case 2: case 13: addSeg(top, right); break;
          case 3: case 12: addSeg(left, right); break;
          case 4: case 11: addSeg(right, bottom); break;
          case 6: case 9: addSeg(top, bottom); break;
          case 7: case 8: addSeg(left, bottom); break;
          case 5: addSeg(left, top); addSeg(right, bottom); break;
          case 10: addSeg(top, right); addSeg(left, bottom); break;
          default: break;
        }
      }
    }
    contours.push({ ratio, segments });
  }
  return contours;
}

/** Point de contrôle Bézier quadratique pour Edge Bundling guidé par centroïdes de communauté/dépôt. */
export function computeBundledControlPoint(ax, ay, bx, by, ca, cb, beta = 0.72) {
  const mx = (ax + bx) * 0.5;
  const my = (ay + by) * 0.5;
  if (!ca || !cb) return [mx, my];
  const gx = (ca.x + cb.x) * 0.5;
  const gy = (ca.y + cb.y) * 0.5;
  return [mx * (1 - beta) + gx * beta, my * (1 - beta) + gy * beta];
}

/**
 * Points intermédiaires de regroupement (Edge Bundling) 2D/3D sans pincement central :
 * chaque extrémité converge doucement vers le centroïde de son propre amas avant de traverser.
 */
export function computeClusterWaypoints3d(ax, ay, az, bx, by, bz, ca, cb, pull = 0.32) {
  if (!ca || !cb) return null;
  const p1x = ax + (ca.x - ax) * pull;
  const p1y = ay + (ca.y - ay) * pull;
  const p1z = az + ((ca.z || 0) - az) * pull;
  const p2x = bx + (cb.x - bx) * pull;
  const p2y = by + (cb.y - by) * pull;
  const p2z = bz + ((cb.z || 0) - bz) * pull;
  return [p1x, p1y, p1z, p2x, p2y, p2z];
}

/** Détecteur anti-collision AABB exact pour labels & badges écran (*label decluttering*). */
export class LabelCollisionGrid {
  constructor(width, height, cellW = 86, cellH = 20) {
    this.width = Math.max(1, width || 1);
    this.height = Math.max(1, height || 1);
    this.cellW = cellW;
    this.cellH = cellH;
    this.boxes = [];
  }

  /** Tente de réserver la boîte `[x, y - h*0.7, x + w, y + h*0.35]` avec marge `pad` px. */
  tryPlace(x, y, textWidth, textHeight = 16, pad = 4) {
    const x0 = x - pad;
    const y0 = y - textHeight * 0.72 - pad;
    const x1 = x + textWidth + pad;
    const y1 = y + textHeight * 0.36 + pad;
    if (x1 < 0 || x0 > this.width || y1 < 0 || y0 > this.height) return false;

    const boxes = this.boxes;
    for (let i = 0; i < boxes.length; i += 4) {
      if (x0 < boxes[i + 2] && x1 > boxes[i] && y0 < boxes[i + 3] && y1 > boxes[i + 1]) {
        return false;
      }
    }
    boxes.push(x0, y0, x1, y1);
    return true;
  }

  /** Réserve une boîte prioritaire (ex. pilule du nœud survolé) même en cas de collision. */
  forcePlace(x, y, textWidth, textHeight = 16, pad = 4) {
    this.boxes.push(
      x - pad,
      y - textHeight * 0.72 - pad,
      x + textWidth + pad,
      y + textHeight * 0.36 + pad
    );
  }
}

/** Résout couleur + échelle de rayon + opacité selon l'une des 6 lentilles d'architecture. */
export function resolveLensNodeStyle(node, lens, light, fallbackColor) {
  if (lens === "community") {
    const cid = node.community_id ?? 0;
    return { color: deterministicColor(`comm:${cid}`, light), alpha: 0.92, scale: 1.0 };
  }
  if (lens === "coupling") {
    const fi = node.fan_in || 0;
    const fo = node.fan_out || 0;
    const pr = node.pagerank || 0;
    const score = Math.min(1.0, (Math.log1p(fi * fo) * 0.16 + pr * 60.0) * 0.65);
    let color = "#38bdf8";
    if (score > 0.72) color = "#ef4444";
    else if (score > 0.46) color = "#f97316";
    else if (score > 0.24) color = "#facc15";
    return {
      color,
      alpha: 0.42 + score * 0.58,
      scale: 0.8 + score * 0.95,
    };
  }
  if (lens === "bridges") {
    const b = node.bridge_score || 0;
    if (b > 0) {
      return {
        color: b >= 3 ? "#f472b6" : "#22d3ee",
        alpha: 1.0,
        scale: 1.2 + Math.min(0.6, b * 0.15),
      };
    }
    return { color: fallbackColor, alpha: 0.12, scale: 0.75 };
  }
  if (lens === "coverage") {
    const docOk = Boolean(node.doc_covered || (node.twin_score && node.twin_score >= 0.48));
    const testOk = Boolean(node.test_covered);
    if (docOk && testOk) return { color: "#22c55e", alpha: 0.95, scale: 1.05 };
    if (testOk) return { color: "#38bdf8", alpha: 0.90, scale: 1.0 };
    if (docOk) return { color: "#f59e0b", alpha: 0.90, scale: 1.0 };
    return { color: "#ef4444", alpha: 0.86, scale: (node.degree || 0) >= 6 ? 1.22 : 0.88 };
  }
  if (lens === "islands") {
    const sz = node.island_size ?? 99;
    const isl = node.island_id ?? 0;
    if (sz <= 12) {
      return { color: deterministicColor(`island:${isl}`, light), alpha: 1.0, scale: 1.25 };
    }
    return { color: fallbackColor, alpha: 0.14, scale: 0.78 };
  }
  return { color: fallbackColor, alpha: 0.90, scale: 1.0 };
}

export function easeInOutCubic(t) {
  return t < 0.5 ? 4 * t * t * t : 1 - Math.pow(-2 * t + 2, 3) / 2;
}

/**
 * Suivi des doigts posés sur une scène tactile. Tant que deux doigts sont posés, `move` renvoie
 * le geste accompli depuis l'appel précédent : milieu des doigts (`x`, `y`), déplacement de ce
 * milieu (`dx`, `dy`) et rapport d'écartement (`scale` > 1 quand les doigts s'écartent).
 */
export class PinchTracker {
  constructor() {
    this.points = new Map();
    this.last = null;
  }

  get active() {
    return this.points.size >= 2;
  }

  measure() {
    const [a, b] = [...this.points.values()];
    return { x: (a.x + b.x) / 2, y: (a.y + b.y) / 2, dist: Math.hypot(a.x - b.x, a.y - b.y) };
  }

  /** Pose un doigt ; renvoie `true` quand le geste devient un pincement. */
  down(id, pos) {
    this.points.set(id, pos);
    this.last = this.active ? this.measure() : null;
    return this.active;
  }

  move(id, pos) {
    if (!this.points.has(id)) return null;
    this.points.set(id, pos);
    if (!this.active || !this.last) return null;
    const now = this.measure();
    const gesture = {
      x: now.x,
      y: now.y,
      dx: now.x - this.last.x,
      dy: now.y - this.last.y,
      scale: this.last.dist > 0 && now.dist > 0 ? now.dist / this.last.dist : 1,
    };
    this.last = now;
    return gesture;
  }

  up(id) {
    this.points.delete(id);
    this.last = this.active ? this.measure() : null;
  }
}

if (typeof window !== "undefined") {
  window.TrimtabMathViz = {
    KIND_COLORS,
    LANG_COLORS,
    hashString,
    deterministicColor,
    escHtml,
    isLightTheme,
    parseColorToRgba,
    computeLodLevel,
    computeSmoothHull,
    computeDensityContours,
    computeBundledControlPoint,
    computeClusterWaypoints3d,
    LabelCollisionGrid,
    resolveLensNodeStyle,
    easeInOutCubic,
    PinchTracker,
  };
}
