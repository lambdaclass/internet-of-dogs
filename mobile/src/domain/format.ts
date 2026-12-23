/**
 * Text for people (ages, battery, distances, speeds, modes) and the status
 * rules behind the map markers. Pure: functions that depend on the current
 * time take `now` (epoch milliseconds). The wording follows the web
 * dashboard's `backend/priv/static/format.js`.
 */

import type {
  BatteryTier,
  Device,
  DeviceConfig,
  MapVisibility,
  Rfc3339,
  TrackingMode,
} from './types';

/** Shown for a value the collar did not report. */
export const NO_VALUE = '—';

type Maybe<T> = T | null | undefined;

const isFiniteNumber = (value: Maybe<number>): value is number =>
  typeof value === 'number' && Number.isFinite(value);

const pad = (value: number) => String(value).padStart(2, '0');

/** `2026-12-22 10:05:00` in the phone's time zone. */
export function formatDateTime(iso: Maybe<Rfc3339>): string {
  const date = new Date(iso ?? NaN);
  if (Number.isNaN(date.getTime())) {
    return NO_VALUE;
  }
  const day = [
    date.getFullYear(),
    pad(date.getMonth() + 1),
    pad(date.getDate()),
  ].join('-');
  const time = [date.getHours(), date.getMinutes(), date.getSeconds()]
    .map(pad)
    .join(':');
  return `${day} ${time}`;
}

/**
 * `just now`, `35 s ago`, `4 min ago`, `5 h ago`, then the date from 48 h on.
 * A time slightly in the future (clock skew) is `just now`.
 */
export function formatAgo(
  iso: Maybe<Rfc3339>,
  now: number = Date.now(),
): string {
  const seconds = Math.round((now - Date.parse(iso ?? '')) / 1000);
  if (!Number.isFinite(seconds)) {
    return NO_VALUE;
  }
  if (seconds < 5) {
    return 'just now';
  }
  if (seconds < 60) {
    return `${seconds} s ago`;
  }
  const minutes = Math.round(seconds / 60);
  if (minutes < 60) {
    return `${minutes} min ago`;
  }
  const hours = Math.round(minutes / 60);
  return hours < 48 ? `${hours} h ago` : formatDateTime(iso).slice(0, 10);
}

/** `82 %` */
export function formatBattery(batteryPct: Maybe<number>): string {
  return isFiniteNumber(batteryPct) ? `${Math.round(batteryPct)} %` : NO_VALUE;
}

/** `Domain.Battery`: the `low` tier starts at this percentage. */
export const LOW_BATTERY_PCT = 20;

/**
 * Whether to warn about the battery: the backend's tier says so (it has
 * hysteresis, so it can stay `low` a little above the threshold), or the
 * latest reading is already low while the tier has not caught up.
 */
export function isLowBattery(
  batteryPct: Maybe<number>,
  tier: BatteryTier = 'normal',
): boolean {
  return (
    tier !== 'normal' ||
    (isFiniteNumber(batteryPct) && batteryPct <= LOW_BATTERY_PCT)
  );
}

/** `Domain.Battery`: the `critical` tier starts at this percentage. */
export const CRITICAL_BATTERY_PCT = 10;

/** The worse of the backend's tier and the latest reading (see `isLowBattery`). */
export function batteryLevel(
  batteryPct: Maybe<number>,
  tier: BatteryTier = 'normal',
): BatteryTier {
  if (
    tier === 'critical' ||
    (isFiniteNumber(batteryPct) && batteryPct <= CRITICAL_BATTERY_PCT)
  ) {
    return 'critical';
  }
  return isLowBattery(batteryPct, tier) ? 'low' : 'normal';
}

const BATTERY_LEVEL_LABELS: Record<BatteryTier, string> = {
  normal: 'Battery',
  low: 'Low battery',
  critical: 'Critical battery',
};

/** `Battery 82 %`, `Low battery 15 %` */
export function formatBatteryStatus(
  batteryPct: Maybe<number>,
  tier: BatteryTier = 'normal',
): string {
  const label = BATTERY_LEVEL_LABELS[batteryLevel(batteryPct, tier)];
  return `${label} ${formatBattery(batteryPct)}`;
}

/** `850 m`, `4.25 km`, `12.3 km` */
export function formatDistance(meters: Maybe<number>): string {
  if (!isFiniteNumber(meters)) {
    return NO_VALUE;
  }
  const rounded = Math.round(meters);
  return rounded < 1000
    ? `${rounded} m`
    : `${(meters / 1000).toFixed(meters < 10_000 ? 2 : 1)} km`;
}

/** Meters per second as `5.4 km/h`. */
export function formatSpeed(metersPerSecond: Maybe<number>): string {
  return isFiniteNumber(metersPerSecond)
    ? `${(metersPerSecond * 3.6).toFixed(1)} km/h`
    : NO_VALUE;
}

/** `35 s`, `4 min 10 s`, `2 h 5 min`, `3 d 4 h` */
export function formatDuration(ms: Maybe<number>): string {
  if (!isFiniteNumber(ms) || ms < 0) {
    return NO_VALUE;
  }
  const seconds = Math.round(ms / 1000);
  const minutes = Math.floor(seconds / 60);
  const hours = Math.floor(minutes / 60);
  const days = Math.floor(hours / 24);
  const join = (major: string, minor: number, unit: string) =>
    minor === 0 ? major : `${major} ${minor} ${unit}`;
  if (minutes === 0) {
    return `${seconds} s`;
  }
  if (hours === 0) {
    return join(`${minutes} min`, seconds % 60, 's');
  }
  if (hours < 48) {
    return join(`${hours} h`, minutes % 60, 'min');
  }
  return join(`${days} d`, hours % 24, 'h');
}

/** Time left, to the minute: `23 h 59 min`, `less than a minute`. */
export function formatRemaining(ms: number): string {
  return ms < 60_000
    ? 'less than a minute'
    : formatDuration(Math.round(ms / 60_000) * 60_000);
}

const TRACKING_MODE_LABELS: Record<TrackingMode, string> = {
  normal: 'Normal',
  live: 'Live',
  eco: 'Eco',
};

export function formatTrackingMode(mode: TrackingMode): string {
  return TRACKING_MODE_LABELS[mode];
}

const MAP_VISIBILITY_LABELS: Record<MapVisibility, string> = {
  private: 'Private',
  lost_only: 'Lost only',
  community: 'Community',
};

export function formatMapVisibility(visibility: MapVisibility): string {
  return MAP_VISIBILITY_LABELS[visibility];
}

// Status ---------------------------------------------------------------------

/** `Domain.Admin.status_thresholds/0`: the `online` multiplier and floor. */
const ONLINE_FACTOR = 2;
const ONLINE_FLOOR_S = 600;

/** The wake cadence fields that decide how old a fix may be. */
export type Cadence = Pick<
  DeviceConfig,
  | 'tracking_mode'
  | 'normal_interval_s'
  | 'live_interval_s'
  | 'eco_interval_s'
  | 'stationary_max_interval_s'
>;

/** How often the collar is expected to report (`Domain.Admin.effective_interval_s/1`). */
export function effectiveIntervalSeconds(config: Cadence): number {
  switch (config.tracking_mode) {
    case 'live':
      return config.live_interval_s;
    case 'eco':
      return config.eco_interval_s;
    case 'normal':
      // A resting collar backs off up to `stationary_max_interval_s`.
      return Math.max(
        config.normal_interval_s,
        config.stationary_max_interval_s,
      );
  }
}

/**
 * Whether the collar's last fix is recent for its cadence: at most
 * `max(2 × effective interval, 10 min)` old, the backend's `online` rule
 * (`Domain.Admin.operational_status/3`). A fixed limit would call a collar
 * in `eco` mode, or on a sleeping pet, offline while it works as configured.
 */
export function isDeviceOnline(
  lastFixAt: Maybe<Rfc3339>,
  config: Cadence,
  now: number = Date.now(),
): boolean {
  const ageSeconds = (now - Date.parse(lastFixAt ?? '')) / 1000;
  const limit = Math.max(
    ONLINE_FACTOR * effectiveIntervalSeconds(config),
    ONLINE_FLOOR_S,
  );
  // An unknown age is NaN, which compares false.
  return ageSeconds <= limit;
}

/**
 * Whether the pet counts as lost now: a report stops counting at
 * `lost_expires_at`, even while `is_lost` is still `true`.
 */
export function isDeviceLost(
  device: Pick<Device, 'is_lost' | 'lost_expires_at'>,
  now: number = Date.now(),
): boolean {
  return (
    device.is_lost &&
    (device.lost_expires_at === null ||
      Date.parse(device.lost_expires_at) > now)
  );
}
