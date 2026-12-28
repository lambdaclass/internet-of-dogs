/**
 * Geometry of fixes and routes: distances, the map region that frames some
 * coordinates and the bounding boxes a region covers, grouping what a map
 * cannot show apart, route statistics, and thinning a long route before it is
 * drawn. Pure, and structurally typed: a `TelemetryPoint` is a `Coordinate`,
 * and so is `react-native-maps`' `LatLng`.
 */

import type { CommunityBoundingBox, TelemetryPoint } from './types';

export interface Coordinate {
  latitude: number;
  longitude: number;
}

/** What `react-native-maps` calls a `Region`: a center and its visible span. */
export interface MapRegion extends Coordinate {
  latitudeDelta: number;
  longitudeDelta: number;
}

/** Mean Earth radius, as in the web dashboard and the backend. */
const EARTH_RADIUS_M = 6_371_008.8;
const RADIANS = Math.PI / 180;

/** Great-circle (Haversine) distance in meters. */
export function distanceMeters(a: Coordinate, b: Coordinate): number {
  const dLat = (b.latitude - a.latitude) * RADIANS;
  const dLng = (b.longitude - a.longitude) * RADIANS;
  const h =
    Math.sin(dLat / 2) ** 2 +
    Math.cos(a.latitude * RADIANS) *
      Math.cos(b.latitude * RADIANS) *
      Math.sin(dLng / 2) ** 2;
  return 2 * EARTH_RADIUS_M * Math.asin(Math.min(1, Math.sqrt(h)));
}

/** The smallest span shown, about 500 m: one fix must not zoom in to the maximum. */
export const MIN_REGION_DELTA = 0.005;
/** Room around the outermost coordinates (1 = none). */
const REGION_PADDING = 1.3;

/** `longitude` in [-180, 180). */
const wrapLongitude = (longitude: number) =>
  ((((longitude + 180) % 360) + 360) % 360) - 180;

/**
 * The region that shows every coordinate with some padding, or `null`
 * without any. Coordinates on both sides of the antimeridian are framed
 * across it, not around the whole world.
 */
export function boundsForCoordinates(
  coordinates: readonly Coordinate[],
): MapRegion | null {
  if (coordinates.length === 0) {
    return null;
  }
  let minLat = Infinity;
  let maxLat = -Infinity;
  let west = Infinity;
  let east = -Infinity;
  // The same longitudes measured from 0 to 360, contiguous at the antimeridian.
  let west360 = Infinity;
  let east360 = -Infinity;
  // A loop, not `Math.min(...array)`: a long route would overflow the stack.
  for (const { latitude, longitude } of coordinates) {
    const longitude360 = longitude < 0 ? longitude + 360 : longitude;
    minLat = Math.min(minLat, latitude);
    maxLat = Math.max(maxLat, latitude);
    west = Math.min(west, longitude);
    east = Math.max(east, longitude);
    west360 = Math.min(west360, longitude360);
    east360 = Math.max(east360, longitude360);
  }
  if (east360 - west360 < east - west) {
    west = west360;
    east = east360;
  }
  const delta = (span: number, max: number) =>
    Math.min(max, Math.max(MIN_REGION_DELTA, span * REGION_PADDING));
  return {
    latitude: (minLat + maxLat) / 2,
    longitude: wrapLongitude((west + east) / 2),
    latitudeDelta: delta(maxLat - minLat, 180),
    longitudeDelta: delta(east - west, 360),
  };
}

/**
 * A place as the API takes it: a map may report longitudes past 180, and
 * digits beyond the sixth (0.1 m) that mean nothing.
 */
export function normalizeCoordinate({
  latitude,
  longitude,
}: Coordinate): Coordinate {
  const round = (degrees: number) => Math.round(degrees * 1e6) / 1e6;
  return {
    latitude: round(latitude),
    longitude: round(wrapLongitude(longitude)),
  };
}

/** On Android the span is `east - west`, negative across the antimeridian. */
const longitudeSpan = ({ longitudeDelta }: MapRegion) =>
  longitudeDelta < 0 ? longitudeDelta + 360 : longitudeDelta;

/** About 1 m: finer digits would only make every small pan a new request. */
const roundDegrees = (degrees: number) => Math.round(degrees * 1e5) / 1e5;

/**
 * The bounding boxes that cover what the map shows, for
 * `GET /api/v1/community/pets` and `/reports`: one, or two when the region
 * crosses the antimeridian, since the API requires `min_lng <= max_lng` (first
 * the part up to 180, then the part from -180).
 */
export function boundingBoxesForRegion(
  region: MapRegion,
): CommunityBoundingBox[] {
  const latitudes = {
    min_lat: roundDegrees(
      Math.max(-90, region.latitude - region.latitudeDelta / 2),
    ),
    max_lat: roundDegrees(
      Math.min(90, region.latitude + region.latitudeDelta / 2),
    ),
  };
  const span = longitudeSpan(region);
  if (span >= 360) {
    return [{ ...latitudes, min_lng: -180, max_lng: 180 }];
  }
  const west = roundDegrees(wrapLongitude(region.longitude - span / 2));
  const east = roundDegrees(west + span);
  return east <= 180
    ? [{ ...latitudes, min_lng: west, max_lng: east }]
    : [
        { ...latitudes, min_lng: west, max_lng: 180 },
        { ...latitudes, min_lng: -180, max_lng: roundDegrees(east - 360) },
      ];
}

/** Whether a place is in the box, edges included (as in the backend). */
export function boxContains(
  box: CommunityBoundingBox,
  { latitude, longitude }: Coordinate,
): boolean {
  return (
    latitude >= box.min_lat &&
    latitude <= box.max_lat &&
    longitude >= box.min_lng &&
    longitude <= box.max_lng
  );
}

// Clustering -----------------------------------------------------------------

/**
 * Regions this high (about 22 km) or lower show every item on its own: pins
 * have room there, and items at the very same place could never be told apart.
 */
export const CLUSTER_ABOVE_LATITUDE_DELTA = 0.2;
/** A cell is at most this part of the region, and at least half of that. */
const CLUSTER_ROWS = 6;
const CLUSTER_COLUMNS = 4;

export interface MapCluster<T> {
  /** The same for the same cell of the grid, whatever is in it. */
  id: string;
  /** In the middle of its items. */
  coordinate: Coordinate;
  /** At least two. */
  items: T[];
}

/**
 * The side of the cells, in degrees, for a region that spans `degrees`: a
 * power of two, so that it stays the same while the map is only moved, although
 * the span it reports then changes a little.
 */
const cellDegrees = (degrees: number, cells: number) =>
  2 ** Math.floor(Math.log2(Math.max(MIN_REGION_DELTA, degrees) / cells));

/**
 * Groups the items that are too close to each other for a map that shows
 * `region`: those in the same cell of a grid. The grid is fixed to the world,
 * not to the region, so moving the map does not regroup them. `singles` are
 * the others, in their order, and every item for which `keepApart` is true.
 */
export function clusterMapItems<T extends Coordinate>(
  items: readonly T[],
  region: MapRegion | null,
  keepApart: (item: T) => boolean = () => false,
): { clusters: MapCluster<T>[]; singles: T[] } {
  if (region === null || region.latitudeDelta <= CLUSTER_ABOVE_LATITUDE_DELTA) {
    return { clusters: [], singles: [...items] };
  }
  const height = cellDegrees(region.latitudeDelta, CLUSTER_ROWS);
  const width = cellDegrees(longitudeSpan(region), CLUSTER_COLUMNS);
  const cellOf = ({ latitude, longitude }: Coordinate) =>
    [
      height,
      width,
      Math.floor(latitude / height),
      Math.floor(wrapLongitude(longitude) / width),
    ].join(':');

  const cells = new Map<string, T[]>();
  for (const item of items) {
    if (!keepApart(item)) {
      const cell = cellOf(item);
      const neighbors = cells.get(cell);
      if (neighbors === undefined) {
        cells.set(cell, [item]);
      } else {
        neighbors.push(item);
      }
    }
  }

  const clusters: MapCluster<T>[] = [];
  const clustered = new Set<T>();
  for (const [id, members] of cells) {
    if (members.length > 1) {
      let latitude = 0;
      let longitude = 0;
      for (const member of members) {
        clustered.add(member);
        latitude += member.latitude / members.length;
        longitude += wrapLongitude(member.longitude) / members.length;
      }
      clusters.push({
        id,
        coordinate: { latitude, longitude },
        items: members,
      });
    }
  }
  return { clusters, singles: items.filter(item => !clustered.has(item)) };
}

export interface RouteStats {
  /** Number of fixes. */
  count: number;
  distanceM: number;
  /** From the first fix to the last. */
  durationMs: number;
  /** The highest speed the collar reported, or `null` when it reported none. */
  maxSpeedMps: number | null;
}

/** Summary of a route whose fixes are sorted oldest first. */
export function computeRouteStats(
  points: readonly TelemetryPoint[],
): RouteStats {
  let distanceM = 0;
  let maxSpeedMps: number | null = null;
  let previous: TelemetryPoint | undefined;
  for (const point of points) {
    if (previous !== undefined) {
      distanceM += distanceMeters(previous, point);
    }
    if (
      point.speed_mps !== null &&
      (maxSpeedMps === null || point.speed_mps > maxSpeedMps)
    ) {
      maxSpeedMps = point.speed_mps;
    }
    previous = point;
  }
  const first = points[0];
  const durationMs =
    first === undefined || previous === undefined
      ? 0
      : Date.parse(previous.recorded_at) - Date.parse(first.recorded_at);
  return {
    count: points.length,
    distanceM,
    durationMs: Math.max(0, durationMs),
    maxSpeedMps,
  };
}

// Thinning -------------------------------------------------------------------

/** Vertices a drawn route may have; more are not visible, only slower. */
export const MAX_ROUTE_VERTICES = 500;
/** The first tolerance tried, below a GNSS fix's own error. */
const INITIAL_TOLERANCE_M = 2;

/** Distance in meters from `p` to the segment `a`-`b`, on a local plane. */
function distanceToSegment(p: Coordinate, a: Coordinate, b: Coordinate) {
  const metersPerDegree = EARTH_RADIUS_M * RADIANS;
  const lngScale = metersPerDegree * Math.cos(a.latitude * RADIANS);
  const bx = wrapLongitude(b.longitude - a.longitude) * lngScale;
  const by = (b.latitude - a.latitude) * metersPerDegree;
  const px = wrapLongitude(p.longitude - a.longitude) * lngScale;
  const py = (p.latitude - a.latitude) * metersPerDegree;
  const lengthSquared = bx * bx + by * by;
  const t =
    lengthSquared === 0
      ? 0
      : Math.min(1, Math.max(0, (px * bx + py * by) / lengthSquared));
  return Math.hypot(px - t * bx, py - t * by);
}

/** Douglas-Peucker, with an explicit stack instead of recursion. */
function simplify<T extends Coordinate>(
  points: readonly T[],
  toleranceM: number,
): T[] {
  const last = points.length - 1;
  const keep = new Set([0, last]);
  const pending: [number, number][] = [[0, last]];
  for (let range = pending.pop(); range !== undefined; range = pending.pop()) {
    const [from, to] = range;
    const a = points[from] as T;
    const b = points[to] as T;
    let farthest = -1;
    let farthestM = toleranceM;
    for (let index = from + 1; index < to; index += 1) {
      const distance = distanceToSegment(points[index] as T, a, b);
      if (distance > farthestM) {
        farthest = index;
        farthestM = distance;
      }
    }
    if (farthest !== -1) {
      keep.add(farthest);
      pending.push([from, farthest], [farthest, to]);
    }
  }
  return points.filter((_point, index) => keep.has(index));
}

/**
 * At most `maxPoints` (>= 2) of the route's own points, first and last
 * included, chosen so the drawn line keeps its shape: corners stay, points
 * along straight stretches go. Shorter routes are returned as they are.
 * For drawing only; statistics and playback use every fix.
 */
export function decimateRoute<T extends Coordinate>(
  points: readonly T[],
  maxPoints: number = MAX_ROUTE_VERTICES,
): readonly T[] {
  let route = points;
  let toleranceM = INITIAL_TOLERANCE_M;
  // Each pass thins the previous result, so passes get cheaper. Doubling the
  // tolerance ends: past the route's size only its two ends are left.
  while (route.length > Math.max(2, maxPoints)) {
    route = simplify(route, toleranceM);
    toleranceM *= 2;
  }
  return route;
}
