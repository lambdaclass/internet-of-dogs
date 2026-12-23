import { QueryClient } from '@tanstack/react-query';

import type { CommunityReportsResult } from '../src/api/queries';
import { queryKeys } from '../src/api/queryKeys';
import {
  applyWsEvent,
  syncQueryCache,
  syncReportsCache,
} from '../src/api/wsCacheSync';
import type { WsEvent } from '../src/api/ws';
import type {
  Alert,
  AlertsResponse,
  CircleSafeZone,
  CommunityPet,
  CommunityPetsResponse,
  CommunityReport,
  CommunityReportUpdate,
  Device,
  DeviceConfig,
  DevicesResponse,
  SafeZonesResponse,
  TelemetryPoint,
} from '../src/domain/types';
import { communityReport, reportDetail } from '../test-utils/fixtures';

const A = '3f2b8f6e-1c1a-4c3e-9a7e-0c9b1f2d4e5a';
const B = '7a1c2d3e-4f50-4617-8293-a4b5c6d7e8f9';

function config(deviceId: string, version = 1): DeviceConfig {
  return {
    device_id: deviceId,
    config_version: version,
    tracking_mode: 'normal',
    normal_interval_s: 300,
    live_interval_s: 10,
    eco_interval_s: 1800,
    stationary_max_interval_s: 3600,
    stationary_radius_m: 25,
    gnss_timeout_warm_s: 75,
    gnss_timeout_cold_s: 90,
    max_batches_per_wake: 4,
  };
}

function device(id: string, name: string, extra: Partial<Device> = {}): Device {
  return {
    id,
    name,
    hardware_id: `hw-${name.toLowerCase()}`,
    created_at: '2026-12-01T10:00:00Z',
    has_token: true,
    battery_tier: 'normal',
    config: config(id),
    map_visibility: 'lost_only',
    approximate_location: true,
    is_lost: false,
    lost_since: null,
    lost_expires_at: null,
    is_favorite: false,
    ring_requested_at: null,
    ...extra,
  };
}

function point(
  deviceId: string,
  recordedAt: string,
  lat = -34.6,
): TelemetryPoint {
  return {
    device_id: deviceId,
    recorded_at: recordedAt,
    received_at: recordedAt,
    latitude: lat,
    longitude: -58.38,
    altitude_m: null,
    accuracy_m: 8,
    speed_mps: null,
    battery_pct: 80,
    signal_rssi: null,
  };
}

function alert(
  id: string,
  recordedAt: string,
  extra: Partial<Alert> = {},
): Alert {
  return {
    id,
    device_id: A,
    safe_zone_id: null,
    alert_type: 'exited_safe_zone',
    message: 'Luna left Home',
    latitude: -34.6,
    longitude: -58.38,
    recorded_at: recordedAt,
    created_at: recordedAt,
    acknowledged_at: null,
    ...extra,
  };
}

function zone(id: string, name: string): CircleSafeZone {
  return {
    id,
    device_id: A,
    name,
    active: true,
    created_at: '2026-12-01T10:00:00Z',
    shape: 'circle',
    center_lat: -34.6,
    center_lng: -58.38,
    radius_m: 100,
  };
}

function pet(id: string, name: string): CommunityPet {
  return {
    pet_id: id,
    name,
    owner_handle: null,
    status: 'lost',
    is_lost: true,
    latitude: -34.6,
    longitude: -58.38,
    is_approximate: false,
    approximate_radius_m: null,
    recorded_at: '2026-12-22T10:00:00Z',
  };
}

function telemetry(p: TelemetryPoint, alerts_triggered: Alert[] = []): WsEvent {
  return {
    type: 'telemetry',
    telemetry: p,
    geofence_status: [],
    alerts_triggered,
  };
}

let queryClient: QueryClient;

beforeEach(() => {
  queryClient = new QueryClient({
    defaultOptions: { queries: { gcTime: Infinity, retry: false } },
  });
});

afterEach(() => {
  queryClient.clear();
});

const devices = () =>
  queryClient.getQueryData<DevicesResponse>(queryKeys.devices)?.devices;

describe('devices', () => {
  it('device_created prepends (newest first) and caches the device', () => {
    queryClient.setQueryData<DevicesResponse>(queryKeys.devices, {
      devices: [device(A, 'Luna')],
    });

    applyWsEvent(queryClient, {
      type: 'device_created',
      device: device(B, 'Rex'),
    });

    expect(devices()?.map(d => d.name)).toEqual(['Rex', 'Luna']);
    expect(queryClient.getQueryData(queryKeys.device(B))).toEqual(
      device(B, 'Rex'),
    );
  });

  it('a repeated device_created does not duplicate', () => {
    queryClient.setQueryData<DevicesResponse>(queryKeys.devices, {
      devices: [device(A, 'Luna')],
    });
    applyWsEvent(queryClient, {
      type: 'device_created',
      device: device(A, 'Luna'),
    });
    expect(devices()).toHaveLength(1);
  });

  it('device_updated replaces the device in place', () => {
    queryClient.setQueryData<DevicesResponse>(queryKeys.devices, {
      devices: [device(B, 'Rex'), device(A, 'Luna')],
    });
    const lost = device(A, 'Luna', {
      is_lost: true,
      lost_since: '2026-12-22T10:00:00Z',
    });

    applyWsEvent(queryClient, { type: 'device_updated', device: lost });

    expect(devices()).toEqual([device(B, 'Rex'), lost]);
  });

  it('a late device_updated does not undo a newer config', () => {
    const changed = { ...config(A, 3), tracking_mode: 'eco' } as const;
    const current = device(A, 'Luna', { config: changed });
    queryClient.setQueryData<DevicesResponse>(queryKeys.devices, {
      devices: [current],
    });
    queryClient.setQueryData(queryKeys.device(A), current);

    applyWsEvent(queryClient, {
      type: 'device_updated',
      device: device(A, 'Luna', { is_lost: true, config: config(A, 2) }),
    });

    const expected = { ...current, is_lost: true };
    expect(devices()).toEqual([expected]);
    expect(queryClient.getQueryData(queryKeys.device(A))).toEqual(expected);
  });

  it('device_deleted removes it from the list and drops its queries', () => {
    queryClient.setQueryData<DevicesResponse>(queryKeys.devices, {
      devices: [device(B, 'Rex'), device(A, 'Luna')],
    });
    queryClient.setQueryData(
      queryKeys.latestTelemetry(A),
      point(A, '2026-12-22T10:00:00Z'),
    );
    queryClient.setQueryData(queryKeys.safeZones(A), { safe_zones: [] });
    queryClient.setQueryData(queryKeys.latestTelemetry(B), null);

    applyWsEvent(queryClient, { type: 'device_deleted', device_id: A });

    expect(devices()?.map(d => d.id)).toEqual([B]);
    expect(
      queryClient.getQueryData(queryKeys.latestTelemetry(A)),
    ).toBeUndefined();
    expect(queryClient.getQueryData(queryKeys.safeZones(A))).toBeUndefined();
    expect(queryClient.getQueryData(queryKeys.latestTelemetry(B))).toBeNull();
    // The list itself survives.
    expect(devices()).toBeDefined();
  });

  it('does not create the list when it was never loaded', () => {
    applyWsEvent(queryClient, {
      type: 'device_created',
      device: device(A, 'Luna'),
    });
    expect(devices()).toBeUndefined();
  });
});

describe('config_updated', () => {
  it('updates the config cache and the config inside the device', () => {
    queryClient.setQueryData<DevicesResponse>(queryKeys.devices, {
      devices: [device(A, 'Luna'), device(B, 'Rex')],
    });
    queryClient.setQueryData(queryKeys.device(A), device(A, 'Luna'));
    queryClient.setQueryData(queryKeys.deviceConfig(A), config(A, 1));
    const live = { ...config(A, 2), tracking_mode: 'live' as const };

    applyWsEvent(queryClient, { type: 'config_updated', config: live });

    expect(queryClient.getQueryData(queryKeys.deviceConfig(A))).toEqual(live);
    expect(devices()?.[0]?.config).toEqual(live);
    expect(devices()?.[1]?.config).toEqual(config(B, 1));
    expect(
      queryClient.getQueryData<Device>(queryKeys.device(A))?.config,
    ).toEqual(live);
  });

  it('never replaces a newer config with an older one', () => {
    queryClient.setQueryData<DevicesResponse>(queryKeys.devices, {
      devices: [device(A, 'Luna', { config: config(A, 5) })],
    });
    queryClient.setQueryData(queryKeys.deviceConfig(A), config(A, 5));

    applyWsEvent(queryClient, { type: 'config_updated', config: config(A, 4) });

    expect(
      queryClient.getQueryData<DeviceConfig>(queryKeys.deviceConfig(A))
        ?.config_version,
    ).toBe(5);
    expect(devices()?.[0]?.config.config_version).toBe(5);
  });
});

describe('safe zones', () => {
  beforeEach(() => {
    queryClient.setQueryData<SafeZonesResponse>(queryKeys.safeZones(A), {
      safe_zones: [zone('z1', 'Home')],
    });
  });

  const zones = () =>
    queryClient.getQueryData<SafeZonesResponse>(queryKeys.safeZones(A))
      ?.safe_zones;

  it('created appends (oldest first), updated replaces, deleted removes', () => {
    applyWsEvent(queryClient, {
      type: 'safe_zone_created',
      safe_zone: zone('z2', 'Park'),
    });
    expect(zones()?.map(z => z.name)).toEqual(['Home', 'Park']);

    applyWsEvent(queryClient, {
      type: 'safe_zone_updated',
      safe_zone: { ...zone('z1', 'Home'), active: false },
    });
    expect(zones()?.map(z => [z.name, z.active])).toEqual([
      ['Home', false],
      ['Park', true],
    ]);

    applyWsEvent(queryClient, {
      type: 'safe_zone_deleted',
      device_id: A,
      safe_zone_id: 'z1',
    });
    expect(zones()?.map(z => z.id)).toEqual(['z2']);
  });

  it('leaves other devices alone', () => {
    applyWsEvent(queryClient, {
      type: 'safe_zone_created',
      safe_zone: { ...zone('z9', 'Other'), device_id: B },
    });
    expect(zones()).toHaveLength(1);
    expect(queryClient.getQueryData(queryKeys.safeZones(B))).toBeUndefined();
  });
});

describe('telemetry', () => {
  it('sets the latest fix, also when none was cached or there was none', () => {
    applyWsEvent(queryClient, telemetry(point(A, '2026-12-22T10:00:00Z')));
    expect(queryClient.getQueryData(queryKeys.latestTelemetry(A))).toEqual(
      point(A, '2026-12-22T10:00:00Z'),
    );

    queryClient.setQueryData(queryKeys.latestTelemetry(B), null);
    applyWsEvent(queryClient, telemetry(point(B, '2026-12-22T10:00:00Z')));
    expect(queryClient.getQueryData(queryKeys.latestTelemetry(B))).toEqual(
      point(B, '2026-12-22T10:00:00Z'),
    );
  });

  it('a backfilled older point does not replace a newer fix', () => {
    queryClient.setQueryData(
      queryKeys.latestTelemetry(A),
      point(A, '2026-12-22T10:05:00Z', 1),
    );

    applyWsEvent(queryClient, telemetry(point(A, '2026-12-22T10:00:00Z', 2)));
    expect(
      queryClient.getQueryData<TelemetryPoint>(queryKeys.latestTelemetry(A))
        ?.latitude,
    ).toBe(1);

    applyWsEvent(queryClient, telemetry(point(A, '2026-12-22T10:06:00Z', 3)));
    expect(
      queryClient.getQueryData<TelemetryPoint>(queryKeys.latestTelemetry(A))
        ?.latitude,
    ).toBe(3);
  });

  it('marks history stale without refetching it', async () => {
    const fetchHistory = jest.fn(async () => ({
      device_id: A,
      count: 0,
      points: [],
    }));
    await queryClient.prefetchQuery({
      queryKey: queryKeys.history(A, { limit: 500 }),
      queryFn: fetchHistory,
    });
    expect(fetchHistory).toHaveBeenCalledTimes(1);

    applyWsEvent(queryClient, telemetry(point(A, '2026-12-22T10:00:00Z')));

    const state = queryClient.getQueryState(
      queryKeys.history(A, { limit: 500 }),
    );
    expect(state?.isInvalidated).toBe(true);
    expect(fetchHistory).toHaveBeenCalledTimes(1);
  });

  it('adds triggered alerts to every alert list of the device, newest first', () => {
    const old = alert('a1', '2026-12-22T09:00:00Z');
    queryClient.setQueryData<AlertsResponse>(queryKeys.alerts(A), {
      device_id: A,
      alerts: [old],
    });
    queryClient.setQueryData<AlertsResponse>(queryKeys.alerts(A, 10), {
      device_id: A,
      alerts: [],
    });
    queryClient.setQueryData<AlertsResponse>(queryKeys.alerts(B), {
      device_id: B,
      alerts: [],
    });
    const fresh = alert('a2', '2026-12-22T10:00:00Z');

    applyWsEvent(
      queryClient,
      telemetry(point(A, '2026-12-22T10:00:00Z'), [fresh]),
    );

    expect(
      queryClient.getQueryData<AlertsResponse>(queryKeys.alerts(A))?.alerts,
    ).toEqual([fresh, old]);
    expect(
      queryClient.getQueryData<AlertsResponse>(queryKeys.alerts(A, 10))?.alerts,
    ).toEqual([fresh]);
    expect(
      queryClient.getQueryData<AlertsResponse>(queryKeys.alerts(B))?.alerts,
    ).toEqual([]);

    // A backfilled batch keeps the order by recorded_at.
    const backfilled = alert('a3', '2026-12-22T09:30:00Z');
    applyWsEvent(
      queryClient,
      telemetry(point(A, '2026-12-22T09:30:00Z'), [backfilled]),
    );
    expect(
      queryClient
        .getQueryData<AlertsResponse>(queryKeys.alerts(A))
        ?.alerts.map(a => a.id),
    ).toEqual(['a2', 'a3', 'a1']);
  });

  it('a battery alert refreshes the device list (battery_tier)', () => {
    queryClient.setQueryData<DevicesResponse>(queryKeys.devices, {
      devices: [device(A, 'Luna')],
    });
    queryClient.setQueryData(queryKeys.latestTelemetry(A), null);

    applyWsEvent(queryClient, telemetry(point(A, '2026-12-22T10:00:00Z')));
    expect(queryClient.getQueryState(queryKeys.devices)?.isInvalidated).toBe(
      false,
    );

    applyWsEvent(
      queryClient,
      telemetry(point(A, '2026-12-22T10:01:00Z'), [
        alert('b1', '2026-12-22T10:01:00Z', { alert_type: 'low_battery' }),
      ]),
    );
    expect(queryClient.getQueryState(queryKeys.devices)?.isInvalidated).toBe(
      true,
    );
    // Only the list, not every per-device query below it.
    expect(
      queryClient.getQueryState(queryKeys.latestTelemetry(A))?.isInvalidated,
    ).toBe(false);
  });
});

it('alert_acknowledged replaces the alert', () => {
  const open = alert('a1', '2026-12-22T09:00:00Z');
  queryClient.setQueryData<AlertsResponse>(queryKeys.alerts(A), {
    device_id: A,
    alerts: [open],
  });
  const acked = { ...open, acknowledged_at: '2026-12-22T09:05:00Z' };

  applyWsEvent(queryClient, {
    type: 'alert_acknowledged',
    device_id: A,
    alert: acked,
  });

  expect(
    queryClient.getQueryData<AlertsResponse>(queryKeys.alerts(A))?.alerts,
  ).toEqual([acked]);
});

describe('community', () => {
  // Buenos Aires, and Fiji on both sides of the antimeridian.
  const HERE = { min_lat: -35, max_lat: -34, min_lng: -59, max_lng: -58 };
  const FIJI = [
    { min_lat: -18, max_lat: -16, min_lng: 177, max_lng: 180 },
    { min_lat: -18, max_lat: -16, min_lng: -180, max_lng: -178 },
  ];
  const all = queryKeys.communityPets({ lost_only: false, areas: [HERE] });
  const lostOnly = queryKeys.communityPets({ lost_only: true, areas: [HERE] });
  const fiji = queryKeys.communityPets({ lost_only: false, areas: FIJI });

  const names = (key: readonly unknown[]) =>
    queryClient
      .getQueryData<CommunityPetsResponse>(key)
      ?.pets.map(({ name }) => name);
  const publish = (published: CommunityPet) =>
    applyWsEvent(queryClient, {
      type: 'community_pet_updated',
      pet: published,
    });

  beforeEach(() => {
    for (const key of [all, lostOnly]) {
      queryClient.setQueryData(key, {
        pets: [pet('p1', 'Toby')],
        truncated: true,
      });
    }
    queryClient.setQueryData(fiji, { pets: [], truncated: false });
  });

  it('moves a listed pet, and keeps the rest of the result', () => {
    publish({ ...pet('p1', 'Toby'), latitude: -34.7 });
    expect(queryClient.getQueryData(all)).toEqual({
      pets: [{ ...pet('p1', 'Toby'), latitude: -34.7 }],
      truncated: true,
    });
  });

  it('adds a pet only to the lists whose area and filter include it', () => {
    publish(pet('p2', 'Kira'));
    publish({ ...pet('p3', 'Milo'), is_lost: false, status: 'community' });
    expect(names(all)).toEqual(['Milo', 'Kira', 'Toby']);
    expect(names(lostOnly)).toEqual(['Kira', 'Toby']);
    expect(names(fiji)).toEqual([]);

    publish({ ...pet('p4', 'Bula'), latitude: -17, longitude: -179 });
    expect(names(fiji)).toEqual(['Bula']);
    expect(names(all)).toHaveLength(3);
  });

  it('drops a pet that was found from the lost ones, and one that left the area', () => {
    publish({ ...pet('p1', 'Toby'), is_lost: false, status: 'community' });
    expect(names(lostOnly)).toEqual([]);
    expect(names(all)).toEqual(['Toby']);

    publish({ ...pet('p1', 'Toby'), latitude: -30 });
    expect(names(all)).toEqual([]);
  });

  it('removes a pet that is no longer shared, everywhere', () => {
    applyWsEvent(queryClient, { type: 'community_pet_removed', pet_id: 'p1' });
    expect(names(all)).toEqual([]);
    expect(names(lostOnly)).toEqual([]);
  });

  it('leaves the reports alone', () => {
    const reports = queryKeys.communityReports({ kind: null, areas: [HERE] });
    const loaded = { reports: [communityReport('p1')], truncated: false };
    queryClient.setQueryData(reports, loaded);
    publish(pet('p2', 'Kira'));
    applyWsEvent(queryClient, { type: 'community_pet_removed', pet_id: 'p1' });
    expect(queryClient.getQueryData(reports)).toBe(loaded);

    // Nothing says what was missed while disconnected.
    applyWsEvent(queryClient, { type: 'connected' });
    expect(queryClient.getQueryState(reports)?.isInvalidated).toBe(true);
  });

  it('does not create a list nobody has loaded', () => {
    queryClient.removeQueries({ queryKey: queryKeys.community });
    publish(pet('p1', 'Toby'));
    expect(
      queryClient.getQueriesData({ queryKey: queryKeys.community }),
    ).toEqual([]);
  });
});

describe('community reports', () => {
  const HERE = { min_lat: -35, max_lat: -34, min_lng: -59, max_lng: -58 };
  const both = queryKeys.communityReports({ kind: null, areas: [HERE] });
  const lostOnly = queryKeys.communityReports({ kind: 'lost', areas: [HERE] });
  const bobby = communityReport('bobby');

  const listed = (key: readonly unknown[]) =>
    queryClient
      .getQueryData<CommunityReportsResult>(key)
      ?.reports.map(({ id }) => id);
  const isStale = (key: readonly unknown[]) =>
    queryClient.getQueryState(key)?.isInvalidated;
  const publish = (
    type: 'community_report_created' | 'community_report_updated',
    report: CommunityReport,
  ) => applyWsEvent(queryClient, { type, report });

  beforeEach(() => {
    for (const key of [both, lostOnly]) {
      queryClient.setQueryData(key, { reports: [bobby], truncated: true });
    }
    queryClient.setQueryData(
      queryKeys.communityReport('bobby'),
      reportDetail(bobby, { contact_info: '555-0100' }),
    );
  });

  it('adds a new one, first, to the lists whose area and kind include it', () => {
    publish('community_report_created', communityReport('kira'));
    publish(
      'community_report_created',
      communityReport('stray', { kind: 'found' }),
    );
    publish(
      'community_report_created',
      communityReport('far', { latitude: 40 }),
    );
    expect(listed(both)).toEqual(['stray', 'kira', 'bobby']);
    expect(listed(lostOnly)).toEqual(['kira', 'bobby']);
    // Nobody has asked for it on its own.
    expect(
      queryClient.getQueryData(queryKeys.communityReport('kira')),
    ).toBeUndefined();
  });

  it('changes an edited one in its place, and asks for its contact again', () => {
    const edited = { ...bobby, colors: 'Black' };
    publish('community_report_updated', edited);
    expect(queryClient.getQueryData(both)).toEqual({
      reports: [edited],
      truncated: true,
    });
    expect(isStale(queryKeys.communityReport('bobby'))).toBe(true);

    publish('community_report_updated', { ...edited, latitude: 40 });
    expect(listed(both)).toEqual([]);
  });

  it.each(['reunited', 'removed'] as const)(
    'takes a %s one off every list',
    status => {
      applyWsEvent(queryClient, {
        type: 'community_report_resolved',
        report_id: 'bobby',
        status,
      });
      expect(listed(both)).toEqual([]);
      expect(listed(lostOnly)).toEqual([]);
      expect(isStale(queryKeys.communityReport('bobby'))).toBe(true);
    },
  );

  it('counts an update, and asks again for both ends of a link', () => {
    const stray = communityReport('stray', { kind: 'found' });
    queryClient.setQueryData(
      queryKeys.communityReport('stray'),
      reportDetail(stray),
    );
    const update: CommunityReportUpdate = {
      id: 'u1',
      kind: 'match_link',
      author_name: 'Leo',
      body: 'Is it this one?',
      latitude: null,
      longitude: null,
      observed_at: null,
      created_at: '2026-12-22T10:00:00Z',
      linked_report: stray,
    };
    applyWsEvent(queryClient, {
      type: 'community_report_update_added',
      report_id: 'bobby',
      update,
    });
    expect(
      queryClient.getQueryData<CommunityReportsResult>(both)?.reports,
    ).toEqual([{ ...bobby, update_count: 1 }]);
    expect(isStale(queryKeys.communityReport('bobby'))).toBe(true);
    expect(isStale(queryKeys.communityReport('stray'))).toBe(true);
  });

  it('a new connection of their feed only says that they may be stale', () => {
    const pets = queryKeys.communityPets({ lost_only: false, areas: [HERE] });
    queryClient.setQueryData(pets, { pets: [], truncated: false });
    queryClient.setQueryData(queryKeys.devices, { devices: [] });
    let send: (event: WsEvent) => void = () => {};
    const unsubscribe = jest.fn();
    const stop = syncReportsCache(
      {
        subscribe: listener => {
          send = listener;
          return unsubscribe;
        },
      },
      queryClient,
    );

    send({ type: 'connected' });
    expect(isStale(both)).toBe(true);
    expect(isStale(queryKeys.communityReport('bobby'))).toBe(true);
    expect(isStale(pets)).toBe(false);
    expect(isStale(queryKeys.devices)).toBe(false);

    send({
      type: 'community_report_resolved',
      report_id: 'bobby',
      status: 'reunited',
    });
    expect(listed(both)).toEqual([]);
    stop();
    expect(unsubscribe).toHaveBeenCalled();
  });
});

it('connected invalidates device and community data (events may have been missed)', () => {
  queryClient.setQueryData<DevicesResponse>(queryKeys.devices, { devices: [] });
  queryClient.setQueryData(queryKeys.latestTelemetry(A), null);
  queryClient.setQueryData(queryKeys.community, { pets: [] });
  queryClient.setQueryData(queryKeys.providers, {
    providers: [],
    demo_mode: false,
    dev_auth_enabled: false,
  });

  applyWsEvent(queryClient, { type: 'connected' });

  expect(queryClient.getQueryState(queryKeys.devices)?.isInvalidated).toBe(
    true,
  );
  expect(
    queryClient.getQueryState(queryKeys.latestTelemetry(A))?.isInvalidated,
  ).toBe(true);
  expect(queryClient.getQueryState(queryKeys.community)?.isInvalidated).toBe(
    true,
  );
  expect(queryClient.getQueryState(queryKeys.providers)?.isInvalidated).toBe(
    false,
  );
});

it('pong changes nothing', () => {
  queryClient.setQueryData<DevicesResponse>(queryKeys.devices, { devices: [] });
  applyWsEvent(queryClient, { type: 'pong' });
  expect(queryClient.getQueryState(queryKeys.devices)?.isInvalidated).toBe(
    false,
  );
});

it('syncQueryCache applies every event of a socket until unsubscribed', () => {
  let listener: ((event: WsEvent) => void) | undefined;
  const unsubscribe = jest.fn();
  const socket = {
    subscribe: jest.fn((l: (event: WsEvent) => void) => {
      listener = l;
      return unsubscribe;
    }),
  };
  queryClient.setQueryData<DevicesResponse>(queryKeys.devices, { devices: [] });

  const stop = syncQueryCache(socket, queryClient);
  listener?.({ type: 'device_created', device: device(A, 'Luna') });
  expect(devices()).toHaveLength(1);

  stop();
  expect(unsubscribe).toHaveBeenCalled();
});
