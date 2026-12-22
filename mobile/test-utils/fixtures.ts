/** Backend objects for tests, complete and overridable. */

import type { Device, DeviceConfig, TelemetryPoint } from '../src/domain/types';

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
