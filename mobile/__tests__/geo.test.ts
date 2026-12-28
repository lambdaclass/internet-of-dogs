import {
  boundingBoxesForRegion,
  boundsForCoordinates,
  boxContains,
  CLUSTER_ABOVE_LATITUDE_DELTA,
  clusterMapItems,
  computeRouteStats,
  decimateRoute,
  distanceMeters,
  MAX_ROUTE_VERTICES,
  MIN_REGION_DELTA,
  normalizeCoordinate,
  type Coordinate,
  type MapRegion,
} from '../src/domain/geo';
import { fix, LUNA, walk } from '../test-utils/fixtures';

const at = (latitude: number, longitude: number): Coordinate => ({
  latitude,
  longitude,
});

it('normalizes a place for the API: 0.1 m, and longitudes within 180', () => {
  expect(normalizeCoordinate(at(-34.603722444, -58.381592777))).toEqual(
    at(-34.603722, -58.381593),
  );
  expect(normalizeCoordinate(at(-17, 181.5))).toEqual(at(-17, -178.5));
  expect(normalizeCoordinate(at(-17, -418.41))).toEqual(at(-17, -58.41));
  // The same meridian.
  expect(normalizeCoordinate(at(90, 180))).toEqual(at(90, -180));
});

describe('distanceMeters', () => {
  it('measures great-circle distances', () => {
    // One degree along a meridian: R * pi / 180.
    expect(distanceMeters(at(0, 0), at(1, 0))).toBeCloseTo(111_195, 0);
    expect(distanceMeters(at(60, 0), at(60, 1))).toBeCloseTo(55_597, -1);
    // Buenos Aires to Madrid, about 10 040 km.
    const km = distanceMeters(at(-34.6037, -58.3816), at(40.4168, -3.7038));
    expect(km / 1000).toBeGreaterThan(10_000);
    expect(km / 1000).toBeLessThan(10_100);
  });

  it('is zero for the same place, and short across the antimeridian', () => {
    expect(distanceMeters(at(10, 20), at(10, 20))).toBe(0);
    expect(distanceMeters(at(0, 179.5), at(0, -179.5))).toBeCloseTo(111_195, 0);
  });

  it('survives antipodes', () => {
    expect(distanceMeters(at(0, 0), at(0, 180))).toBeCloseTo(20_015_115, -1);
  });
});

describe('clusterMapItems', () => {
  /** Centered on Buenos Aires: 1.4° x 1°, in cells of 0.125° x 0.25°. */
  const REGION: MapRegion = {
    latitude: -34.6,
    longitude: -58.4,
    latitudeDelta: 1.4,
    longitudeDelta: 1,
  };
  const [a, b, c, far] = [
    at(-34.6, -58.4),
    at(-34.61, -58.38),
    at(-34.59, -58.45),
    at(-34.2, -58.4),
  ] as const;

  it('groups what is close, in the middle of it, and leaves the rest', () => {
    const { clusters, singles } = clusterMapItems([a, far, b, c], REGION);
    expect(clusters).toEqual([
      {
        id: expect.any(String),
        coordinate: {
          latitude: expect.closeTo(-34.6, 9),
          longitude: expect.closeTo(-58.41, 9),
        },
        items: [a, b, c],
      },
    ]);
    expect(clusters[0]?.items[0]).toBe(a);
    expect(singles).toEqual([far]);
  });

  it('groups nothing without a region, nor up to about 22 km', () => {
    const items = [a, { ...a }, b];
    const alone = { clusters: [], singles: items };
    expect(clusterMapItems(items, null)).toEqual(alone);
    const near = { ...REGION, latitudeDelta: CLUSTER_ABOVE_LATITUDE_DELTA };
    expect(clusterMapItems(items, near)).toEqual(alone);
    expect(
      clusterMapItems(items, { ...near, latitudeDelta: 0.21 }).clusters,
    ).toHaveLength(1);
  });

  it('separates them step by step on the way in', () => {
    const items = [a, far, at(-32.95, -60.65)];
    const count = (latitudeDelta: number) => {
      const { clusters, singles } = clusterMapItems(items, {
        ...REGION,
        latitudeDelta,
        longitudeDelta: latitudeDelta * 0.7,
      });
      return [clusters.length, singles.length];
    };
    expect(count(100)).toEqual([1, 0]);
    expect(count(6)).toEqual([1, 1]);
    expect(count(1)).toEqual([0, 3]);
  });

  it('keeps the same groups while the map is only moved', () => {
    const ids = (region: MapRegion) =>
      clusterMapItems([a, far, b, c], region).clusters.map(({ id }) => id);
    const before = ids(REGION);
    expect(before).toHaveLength(1);
    expect(
      ids({
        ...REGION,
        latitude: -34.37,
        longitude: -58.13,
        // The same height is a few more degrees nearer the equator.
        latitudeDelta: 1.404,
      }),
    ).toEqual(before);
  });

  it('keeps apart what it is told to', () => {
    const { clusters, singles } = clusterMapItems(
      [a, b, c],
      REGION,
      item => item === b,
    );
    expect(clusters.map(({ items }) => items)).toEqual([[a, c]]);
    expect(singles).toEqual([b]);
  });

  it('takes longitudes past 180, and the negative span of Android', () => {
    const fiji = { latitude: -17, longitude: 179.5, latitudeDelta: 8 };
    const items = [at(-17.1, -179.9), at(-17.2, 180.2)];
    for (const longitudeDelta of [6, 6 - 360]) {
      const { clusters } = clusterMapItems(items, { ...fiji, longitudeDelta });
      expect(clusters.map(({ coordinate }) => coordinate)).toEqual([
        {
          latitude: expect.closeTo(-17.15, 9),
          longitude: expect.closeTo(-179.85, 9),
        },
      ]);
    }
  });

  it('gives each cluster a smaller region than the one it was in', () => {
    // The corners of one cell, the most that a cluster can span.
    const corners = [at(-34.625, -58.5), at(-34.5001, -58.2501)];
    const [cluster] = clusterMapItems(corners, REGION).clusters;
    const bounds = boundsForCoordinates(cluster?.items ?? []);
    expect(bounds?.latitudeDelta).toBeLessThan(REGION.latitudeDelta / 2);
    expect(bounds?.longitudeDelta).toBeLessThan(REGION.longitudeDelta / 2);
  });
});

describe('boundsForCoordinates', () => {
  it('has no region without coordinates', () => {
    expect(boundsForCoordinates([])).toBeNull();
  });

  it('shows some surroundings of a single place', () => {
    expect(boundsForCoordinates([at(-34.6, -58.4)])).toEqual({
      latitude: -34.6,
      longitude: expect.closeTo(-58.4, 9),
      latitudeDelta: MIN_REGION_DELTA,
      longitudeDelta: MIN_REGION_DELTA,
    });
  });

  it('centers on the extremes, with padding', () => {
    const region = boundsForCoordinates([at(10, 20), at(12, 26), at(11, 21)]);
    expect(region?.latitude).toBeCloseTo(11);
    expect(region?.longitude).toBeCloseTo(23);
    expect(region?.latitudeDelta).toBeCloseTo(2.6);
    expect(region?.longitudeDelta).toBeCloseTo(7.8);
  });

  it('crosses the antimeridian instead of going around the world', () => {
    const region = boundsForCoordinates([at(0, 179), at(0, -178)]);
    expect(region?.longitude).toBeCloseTo(-179.5);
    expect(region?.longitudeDelta).toBeCloseTo(3.9);
  });

  it('never exceeds the globe', () => {
    const region = boundsForCoordinates([at(-89, -90), at(89, 80)]);
    expect(region?.latitudeDelta).toBe(180);
    expect(region?.longitudeDelta).toBeLessThanOrEqual(360);
  });

  it('handles routes longer than the argument limit of a call', () => {
    const many = Array.from({ length: 200_000 }, () => at(1, 2));
    expect(boundsForCoordinates(many)?.latitude).toBe(1);
  });
});

describe('boundingBoxesForRegion', () => {
  const region = (
    latitude: number,
    longitude: number,
    latitudeDelta: number,
    longitudeDelta: number,
  ) => ({ latitude, longitude, latitudeDelta, longitudeDelta });

  it('is one box around the center', () => {
    expect(boundingBoxesForRegion(region(-34.6, -58.4, 0.2, 0.4))).toEqual([
      { min_lat: -34.7, max_lat: -34.5, min_lng: -58.6, max_lng: -58.2 },
    ]);
  });

  it.each([
    ['centered east of it', region(-17, 179, 2, 6), 176, -178],
    ['centered west of it', region(-17, -179, 2, 6), 178, -176],
    ['centered on it', region(-17, 180, 2, 6), 177, -177],
    // Google's map on Android reports `east - west`: -177 - 177.
    ['with a negative span', region(-17, 180, 2, -354), 177, -177],
  ])('splits at the antimeridian, %s', (_name, visible, west, east) => {
    expect(boundingBoxesForRegion(visible)).toEqual([
      { min_lat: -18, max_lat: -16, min_lng: west, max_lng: 180 },
      { min_lat: -18, max_lat: -16, min_lng: -180, max_lng: east },
    ]);
  });

  it('does not split a region that only touches the antimeridian', () => {
    expect(boundingBoxesForRegion(region(0, 175, 2, 10))).toEqual([
      { min_lat: -1, max_lat: 1, min_lng: 170, max_lng: 180 },
    ]);
    expect(boundingBoxesForRegion(region(0, -175, 2, 10))).toEqual([
      { min_lat: -1, max_lat: 1, min_lng: -180, max_lng: -170 },
    ]);
  });

  it('never leaves the globe', () => {
    expect(boundingBoxesForRegion(region(60, 20, 170, 360))).toEqual([
      { min_lat: -25, max_lat: 90, min_lng: -180, max_lng: 180 },
    ]);
  });

  it('only makes boxes the API accepts, wherever the map is', () => {
    for (let longitude = -180; longitude <= 180; longitude += 7.3) {
      for (const span of [0.000001, 0.01, 12.34567, 179.9, 359.99]) {
        const boxes = boundingBoxesForRegion(region(88, longitude, 9, span));
        for (const box of boxes) {
          expect(box.min_lat).toBeLessThanOrEqual(box.max_lat);
          expect(box.max_lat).toBeLessThanOrEqual(90);
          expect(box.min_lng).toBeGreaterThanOrEqual(-180);
          expect(box.min_lng).toBeLessThanOrEqual(box.max_lng);
          expect(box.max_lng).toBeLessThanOrEqual(180);
          // The backend does not read exponents such as 1e-7.
          expect(Object.values(box).join()).not.toContain('e');
        }
        const width = boxes.reduce((sum, b) => sum + b.max_lng - b.min_lng, 0);
        expect(width).toBeCloseTo(span, 4);
      }
    }
  });
});

it('boxContains includes the edges', () => {
  const box = { min_lat: -18, max_lat: -16, min_lng: 177, max_lng: 180 };
  expect(boxContains(box, at(-17, 178))).toBe(true);
  expect(boxContains(box, at(-18, 180))).toBe(true);
  expect(boxContains(box, at(-17, -179))).toBe(false);
  expect(boxContains(box, at(-15, 178))).toBe(false);
});

describe('computeRouteStats', () => {
  it('sums the legs, and takes the time and the reported maximum speed', () => {
    const stats = computeRouteStats(walk(LUNA, 5, 60));
    expect(stats.count).toBe(5);
    expect(stats.distanceM).toBeCloseTo(4 * 111.195, 1);
    expect(stats.durationMs).toBe(4 * 60_000);
    expect(stats.maxSpeedMps).toBe(2);
  });

  it('is empty for no fixes, and still for one without a speed', () => {
    expect(computeRouteStats([])).toEqual({
      count: 0,
      distanceM: 0,
      durationMs: 0,
      maxSpeedMps: null,
    });
    expect(computeRouteStats([fix(LUNA)])).toEqual({
      count: 1,
      distanceM: 0,
      durationMs: 0,
      maxSpeedMps: null,
    });
  });
});

describe('decimateRoute', () => {
  /** A wandering route: no two legs in line. */
  const wiggle = (count: number) =>
    Array.from({ length: count }, (_, index) =>
      at(
        -34.6 + index * 0.0002,
        -58.4 + Math.sin(index) * 0.002 + Math.cos(index / 7) * 0.003,
      ),
    );

  it('returns a short route as it is', () => {
    const route = wiggle(MAX_ROUTE_VERTICES);
    expect(decimateRoute(route)).toBe(route);
  });

  it('caps a long route and keeps its ends and its order', () => {
    const route = wiggle(5000);
    const drawn = decimateRoute(route);
    expect(drawn.length).toBeLessThanOrEqual(MAX_ROUTE_VERTICES);
    expect(drawn.length).toBeGreaterThan(2);
    expect(drawn[0]).toBe(route[0]);
    expect(drawn[drawn.length - 1]).toBe(route[route.length - 1]);
    const order = drawn.map(point => route.indexOf(point));
    expect(order).toEqual([...order].sort((a, b) => a - b));
  });

  it('keeps corners and drops points in line', () => {
    const east = Array.from({ length: 50 }, (_, i) => at(0, i * 0.0001));
    const north = Array.from({ length: 50 }, (_, i) =>
      at((i + 1) * 0.0001, 49 * 0.0001),
    );
    const route = [...east, ...north];
    expect(decimateRoute(route, 10)).toEqual([route[0], route[49], route[99]]);
  });

  it('ends for a pet that did not move', () => {
    const still = Array.from({ length: 1000 }, () => at(1, 1));
    expect(decimateRoute(still)).toHaveLength(2);
  });

  it('never goes below the two ends', () => {
    expect(decimateRoute(wiggle(10), 1)).toHaveLength(2);
  });
});
