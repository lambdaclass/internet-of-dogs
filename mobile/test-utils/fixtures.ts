/** Backend objects for tests, complete and overridable. */

import type {
  Alert,
  CommunityPet,
  CommunityReport,
  CommunityReportDetail,
  Device,
  DeviceConfig,
  TelemetryPoint,
} from '../src/domain/types';

export const LUNA = '3f2b8f6e-1c1a-4c3e-9a7e-0c9b1f2d4e5a';
export const REX = '7a1c2d3e-4f50-4617-8293-a4b5c6d7e8f9';
export const DEVICE_TOKEN = `ptk_${'4d'.repeat(32)}`;

/** `Domain.DeviceConfig.default/1`. */
export function deviceConfig(
  deviceId: string,
  overrides: Partial<DeviceConfig> = {},
): DeviceConfig {
  return {
    device_id: deviceId,
    config_version: 1,
    tracking_mode: 'normal',
    normal_interval_s: 300,
    live_interval_s: 30,
    eco_interval_s: 900,
    stationary_max_interval_s: 1800,
    stationary_radius_m: 25,
    gnss_timeout_warm_s: 75,
    gnss_timeout_cold_s: 90,
    max_batches_per_wake: 8,
    ...overrides,
  };
}

export function device(
  id: string,
  name: string,
  overrides: Partial<Device> = {},
): Device {
  return {
    id,
    name,
    hardware_id: `hw-${name.toLowerCase()}`,
    created_at: '2026-12-01T10:00:00Z',
    has_token: true,
    battery_tier: 'normal',
    config: deviceConfig(id),
    map_visibility: 'lost_only',
    approximate_location: true,
    is_lost: false,
    lost_since: null,
    lost_expires_at: null,
    is_favorite: false,
    ring_requested_at: null,
    ...overrides,
  };
}

export function fix(
  deviceId: string,
  overrides: Partial<TelemetryPoint> = {},
): TelemetryPoint {
  const recordedAt = overrides.recorded_at ?? new Date().toISOString();
  return {
    device_id: deviceId,
    recorded_at: recordedAt,
    received_at: recordedAt,
    latitude: -34.6037,
    longitude: -58.3816,
    altitude_m: null,
    accuracy_m: 12,
    speed_mps: null,
    battery_pct: 82,
    signal_rssi: null,
    ...overrides,
  };
}

export function alert(
  id: string,
  deviceId: string,
  overrides: Partial<Alert> = {},
): Alert {
  const recordedAt = overrides.recorded_at ?? new Date().toISOString();
  return {
    id,
    device_id: deviceId,
    safe_zone_id: null,
    alert_type: 'exited_safe_zone',
    message: "Luna left safe zone 'Home' (120.0 m from center)",
    latitude: -34.6037,
    longitude: -58.3816,
    recorded_at: recordedAt,
    created_at: recordedAt,
    acknowledged_at: null,
    ...overrides,
  };
}

/** Shared with the community at an approximate position, unless overridden. */
export function communityPet(
  id: string,
  name: string,
  overrides: Partial<CommunityPet> = {},
): CommunityPet {
  return {
    pet_id: id,
    name,
    owner_handle: null,
    status: overrides.is_lost ? 'lost' : 'community',
    is_lost: false,
    latitude: -34.6,
    longitude: -58.38,
    is_approximate: !overrides.is_lost,
    approximate_radius_m: overrides.is_lost ? null : 150,
    recorded_at: new Date().toISOString(),
    ...overrides,
  };
}

/** An active report of a lost dog, as lists and events show it, unless overridden. */
export function communityReport(
  id: string,
  overrides: Partial<CommunityReport> = {},
): CommunityReport {
  const createdAt = overrides.created_at ?? new Date().toISOString();
  return {
    id,
    kind: 'lost',
    status: 'active',
    pet_name: overrides.kind === 'found' ? null : 'Bobby',
    size: 'medium',
    colors: 'Brown',
    breed: null,
    has_collar: 'unknown',
    custody_state: null,
    description: 'Shy, with a red scarf',
    latitude: -34.6,
    longitude: -58.38,
    location_note: null,
    observed_at: createdAt,
    created_at: createdAt,
    updated_at: createdAt,
    expires_at: new Date(
      Date.parse(createdAt) + 30 * 24 * 3600_000,
    ).toISOString(),
    linked_pet_id: null,
    photos: [],
    update_count: 0,
    ...overrides,
  };
}

/** The same report asked for on its own: another person's, unless overridden. */
export function reportDetail(
  report: CommunityReport,
  overrides: Partial<CommunityReportDetail> = {},
): CommunityReportDetail {
  return {
    ...report,
    contact_name: null,
    contact_info: null,
    can_manage: false,
    updates: [],
    ...overrides,
  };
}

/** `count` fixes heading north, `stepSeconds` apart, oldest first. */
export function walk(
  deviceId: string,
  count: number,
  stepSeconds = 60,
): TelemetryPoint[] {
  const start = Date.parse('2026-12-22T10:00:00Z');
  return Array.from({ length: count }, (_, index) =>
    fix(deviceId, {
      recorded_at: new Date(start + index * stepSeconds * 1000).toISOString(),
      latitude: -34.6 + index * 0.001,
      speed_mps: index % 3,
    }),
  );
}

export const minutesAgo = (minutes: number) =>
  new Date(Date.now() - minutes * 60_000).toISOString();
