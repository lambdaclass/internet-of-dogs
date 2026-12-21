// Polygon safe zone geometry, shared by the zone editor, the map and browser
// tests. Pure functions on `{ lat, lng }` vertices: no DOM, no Leaflet.
//
// `validatePolygon` mirrors backend/lib/internet_of_dogs/domain/polygon.ex:
// the same rules, checked in the same order, on a closed ring (the last
// vertex repeats the first). Messages are written for the editor rather than
// copied from the API, which also answers with a 400 and its own message.
//
// A ring crosses the antimeridian when one of its edges joins longitudes more
// than 180 degrees apart; on the sphere that edge takes the short way across
// ±180. Such a ring is checked after shifting negative longitudes by +360,
// like the backend and PostGIS `ST_ShiftLongitude` do.

/** At least 3 distinct vertices plus the closing vertex. */
export const MIN_ENTRIES = 4;
/** Upper bound on ring entries, closing vertex included. */
export const MAX_ENTRIES = 256;
/** Distinct vertices a zone needs, and may have. */
export const MIN_POINTS = MIN_ENTRIES - 1;
export const MAX_POINTS = MAX_ENTRIES - 1;
/** Smallest accepted shoelace area, in square degrees. */
export const MIN_AREA = 1e-12;
/** Longitude span limit (exclusive), in degrees. */
export const MAX_LONGITUDE_SPAN = 180;

const EARTH_RADIUS_M = 6_371_008.8;
const toRadians = (degrees) => (degrees * Math.PI) / 180;

const samePoint = (a, b) => a.lat === b.lat && a.lng === b.lng;

/** Whether the last vertex repeats the first one. */
export function isClosed(vertices) {
  return vertices.length > 1 && samePoint(vertices[0], vertices[vertices.length - 1]);
}

/** A closed copy of the ring: the first vertex appended unless already closed. */
export function closeRing(vertices) {
  const ring = vertices.map(({ lat, lng }) => ({ lat, lng }));
  if (ring.length > 0 && !isClosed(ring)) ring.push({ ...ring[0] });
  return ring;
}

/** The distinct vertices of a ring: drops the closing vertex if present. */
export function openRing(vertices) {
  const ring = vertices.map(({ lat, lng }) => ({ lat, lng }));
  if (isClosed(ring)) ring.pop();
  return ring;
}

/** Whether a ring has an edge across the antimeridian (closing edge included). */
export function hasAntimeridianWrap(vertices) {
  const ring = closeRing(vertices);
  for (let i = 1; i < ring.length; i += 1) {
    if (Math.abs(ring[i].lng - ring[i - 1].lng) > 180) return true;
  }
  return false;
}

/** Bring a longitude into [-180, 180]. */
export function wrapLongitude(lng) {
  if (lng >= -180 && lng <= 180) return lng;
  return ((((lng + 180) % 360) + 360) % 360) - 180;
}

/**
 * Longitudes made continuous for drawing on a flat map: each one is moved by
 * a multiple of 360 to within 180 degrees of the previous vertex, so a ring
 * across the antimeridian is drawn as one compact shape.
 */
export function unwrapLongitudes(vertices) {
  const result = [];
  for (const { lat, lng } of vertices) {
    const previous = result[result.length - 1];
    let next = lng;
    if (previous) {
      while (next - previous.lng > 180) next -= 360;
      while (next - previous.lng < -180) next += 360;
    }
    result.push({ lat, lng: next });
  }
  return result;
}

/** Planar `{ x, y }` points of a closed ring (`x` shifted when it wraps). */
function planar(ring) {
  const shift = hasAntimeridianWrap(ring);
  return ring.map(({ lat, lng }) => ({ x: shift && lng < 0 ? lng + 360 : lng, y: lat }));
}

const orientation = (a, b, c) => (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x);

/** Whether `p`, collinear with `a` and `b`, lies on the segment. */
const within = (a, b, p) =>
  p.x >= Math.min(a.x, b.x) && p.x <= Math.max(a.x, b.x) && p.y >= Math.min(a.y, b.y) && p.y <= Math.max(a.y, b.y);

/** "crossing", "touching" or null. */
function classify(p1, p2, p3, p4) {
  const d1 = Math.sign(orientation(p3, p4, p1));
  const d2 = Math.sign(orientation(p3, p4, p2));
  const d3 = Math.sign(orientation(p1, p2, p3));
  const d4 = Math.sign(orientation(p1, p2, p4));
  if (d1 * d2 < 0 && d3 * d4 < 0) return "crossing";
  if (
    (d1 === 0 && within(p3, p4, p1)) ||
    (d2 === 0 && within(p3, p4, p2)) ||
    (d3 === 0 && within(p1, p2, p3)) ||
    (d4 === 0 && within(p1, p2, p4))
  ) {
    return "touching";
  }
  return null;
}

/** Consecutive edges `previous -> shared -> next` turning back on themselves. */
function folds(previous, shared, next) {
  const dot = (shared.x - previous.x) * (next.x - shared.x) + (shared.y - previous.y) * (next.y - shared.y);
  return Math.sign(orientation(previous, shared, next)) === 0 && dot < 0;
}

/**
 * The first conflict between edges of a closed planar ring, or null. With
 * `properOnly`, only edges crossing each other count; otherwise touching or
 * overlapping edges and folds at a vertex count too.
 */
function findIntersection(points, properOnly) {
  const last = points.length - 2;
  for (let i = 0; i <= last; i += 1) {
    for (let j = i + 1; j <= last; j += 1) {
      const consecutive = j === i + 1;
      const wraps = i === 0 && j === last;
      if (consecutive || wraps) {
        if (properOnly) continue;
        const [previous, shared, next] = consecutive
          ? [points[i], points[i + 1], points[j + 1]]
          : [points[j], points[0], points[1]];
        if (folds(previous, shared, next)) return { kind: "fold", vertex: consecutive ? j : 0 };
        continue;
      }
      const kind = classify(points[i], points[i + 1], points[j], points[j + 1]);
      if (kind === "crossing" || (kind === "touching" && !properOnly)) return { kind, edges: [i, j] };
    }
  }
  return null;
}

/** Shoelace area in square degrees, relative to the first point. */
function signedArea(points) {
  if (points.length === 0) return 0;
  const origin = points[0];
  let twice = 0;
  for (let i = 1; i < points.length; i += 1) {
    const a = points[i - 1];
    const b = points[i];
    twice += (a.x - origin.x) * (b.y - origin.y) - (b.x - origin.x) * (a.y - origin.y);
  }
  return twice / 2;
}

const pointLabel = (index, count) => `point ${(index % count) + 1}`;

/**
 * Validate a closed ring with the backend's rules.
 * @param {{lat: number, lng: number}[]} vertices closing vertex included
 * @returns {{valid: true, error: null, code: null} | {valid: false, error: string, code: string}}
 */
export function validatePolygon(vertices) {
  const fail = (code, error) => ({ valid: false, error, code });
  if (!Array.isArray(vertices) || vertices.length < MIN_ENTRIES) {
    return fail("too_few", `Add at least ${MIN_POINTS} points.`);
  }
  if (vertices.length > MAX_ENTRIES) {
    return fail("too_many", `A zone can have at most ${MAX_POINTS} points.`);
  }
  const points = vertices.length - 1;
  for (const [index, vertex] of vertices.entries()) {
    const { lat, lng } = vertex ?? {};
    if (!Number.isFinite(lat) || lat < -90 || lat > 90 || !Number.isFinite(lng) || lng < -180 || lng > 180) {
      return fail("out_of_range", `${pointLabel(index, points)} is outside the valid latitude/longitude range.`);
    }
  }
  if (!isClosed(vertices)) return fail("unclosed", "The outline must be closed: its last point must repeat the first.");

  const ring = planar(vertices);
  const xs = ring.map((point) => point.x);
  if (Math.max(...xs) - Math.min(...xs) >= MAX_LONGITUDE_SPAN) {
    return fail("too_wide", "A zone must span less than 180° of longitude.");
  }
  for (let i = 1; i < ring.length; i += 1) {
    if (ring[i].x === ring[i - 1].x && ring[i].y === ring[i - 1].y) {
      return fail("repeated", `${pointLabel(i, points)} is on top of the point before it.`);
    }
  }
  for (let i = 0; i < points; i += 1) {
    for (let j = i + 1; j < points; j += 1) {
      if (ring[i].x === ring[j].x && ring[i].y === ring[j].y) {
        return fail("repeated", `${pointLabel(j, points)} is on top of ${pointLabel(i, points)}.`);
      }
    }
  }
  const crossing = findIntersection(ring, true);
  if (crossing) return fail("self_intersecting", "The outline crosses itself. Drag a point to untangle it.");
  if (Math.abs(signedArea(ring)) <= MIN_AREA) {
    return fail("zero_area", "The points are (almost) in a straight line: the zone needs an area.");
  }
  const conflict = findIntersection(ring, false);
  if (conflict) {
    return fail(
      "self_intersecting",
      conflict.kind === "fold"
        ? `The outline folds back on itself at ${pointLabel(conflict.vertex, points)}.`
        : "The outline touches itself. Move a point so its edges do not meet.",
    );
  }
  return { valid: true, error: null, code: null };
}

/**
 * Whether the ring crosses, touches or folds over itself (closing edge
 * included). The ring may be open or closed.
 */
export function isSelfIntersecting(vertices) {
  const ring = closeRing(vertices);
  if (ring.length < MIN_ENTRIES) return false;
  return findIntersection(planar(ring), false) !== null;
}

/**
 * Area-weighted centroid `{ lat, lng }` of a ring (open or closed), with the
 * longitude back in [-180, 180]. Falls back to the vertex average for
 * degenerate rings, and returns null for an empty one.
 */
export function polygonCentroid(vertices) {
  const ring = closeRing(vertices);
  if (ring.length === 0) return null;
  const points = planar(ring);
  const origin = points[0];
  let twice = 0;
  let cx = 0;
  let cy = 0;
  for (let i = 1; i < points.length; i += 1) {
    const ax = points[i - 1].x - origin.x;
    const ay = points[i - 1].y - origin.y;
    const bx = points[i].x - origin.x;
    const by = points[i].y - origin.y;
    const cross = ax * by - bx * ay;
    twice += cross;
    cx += (ax + bx) * cross;
    cy += (ay + by) * cross;
  }
  if (Math.abs(twice) <= MIN_AREA) {
    const open = points.slice(0, Math.max(1, points.length - 1));
    const lng = open.reduce((sum, point) => sum + point.x, 0) / open.length;
    const lat = open.reduce((sum, point) => sum + point.y, 0) / open.length;
    return { lat, lng: wrapLongitude(lng) };
  }
  return { lat: origin.y + cy / (3 * twice), lng: wrapLongitude(origin.x + cx / (3 * twice)) };
}

/** Planar point for `lng` in the ring's longitude range, or null when outside it. */
function locate(points, lat, lng) {
  const xs = points.map((point) => point.x);
  const min = Math.min(...xs);
  const max = Math.max(...xs);
  const x = [lng, lng + 360, lng - 360].find((candidate) => candidate >= min && candidate <= max);
  return x === undefined ? null : { x, y: lat };
}

/**
 * Whether a point is inside the ring or on its boundary (planar
 * longitude/latitude edges, like the backend's `polygon.contains`).
 */
export function containsPoint(vertices, lat, lng) {
  const ring = closeRing(vertices);
  if (ring.length < MIN_ENTRIES) return false;
  const points = planar(ring);
  const p = locate(points, lat, lng);
  if (!p) return false;
  let inside = false;
  for (let i = 1; i < points.length; i += 1) {
    const a = points[i - 1];
    const b = points[i];
    if (orientation(a, b, p) === 0 && within(a, b, p)) return true;
    if (a.y > p.y !== b.y > p.y && p.x < a.x + ((p.y - a.y) * (b.x - a.x)) / (b.y - a.y)) inside = !inside;
  }
  return inside;
}

/**
 * Approximate distance in metres from a point to the ring: 0 inside or on
 * it, else the distance to the nearest edge on a local equirectangular
 * projection. Only an estimate until the server's value arrives.
 */
export function distanceToPolygonMeters(vertices, lat, lng) {
  const ring = closeRing(vertices);
  if (ring.length < 2) return Number.NaN;
  if (containsPoint(ring, lat, lng)) return 0;
  const points = planar(ring);
  const xs = points.map((point) => point.x);
  const mid = (Math.min(...xs) + Math.max(...xs)) / 2;
  // The representative of the point's longitude nearest the ring.
  let x = lng;
  while (x - mid > 180) x -= 360;
  while (x - mid < -180) x += 360;
  const scaleX = EARTH_RADIUS_M * toRadians(1) * Math.cos(toRadians(lat));
  const scaleY = EARTH_RADIUS_M * toRadians(1);
  const p = { x: x * scaleX, y: lat * scaleY };
  let best = Infinity;
  for (let i = 1; i < points.length; i += 1) {
    const a = { x: points[i - 1].x * scaleX, y: points[i - 1].y * scaleY };
    const b = { x: points[i].x * scaleX, y: points[i].y * scaleY };
    const dx = b.x - a.x;
    const dy = b.y - a.y;
    const length2 = dx * dx + dy * dy;
    const t = length2 === 0 ? 0 : Math.max(0, Math.min(1, ((p.x - a.x) * dx + (p.y - a.y) * dy) / length2));
    best = Math.min(best, Math.hypot(p.x - (a.x + t * dx), p.y - (a.y + t * dy)));
  }
  return best;
}
