import { compareAlerts, formatAlertType } from '../src/domain/alerts';
import { mergeCommunityPets } from '../src/domain/community';
import {
  batteryLevel,
  effectiveIntervalSeconds,
  formatAgo,
  formatBattery,
  formatBatteryStatus,
  formatDateTime,
  formatDistance,
  formatDuration,
  formatRemaining,
  formatSpeed,
  formatTrackingMode,
  isDeviceLost,
  isDeviceOnline,
  isLowBattery,
} from '../src/domain/format';
import {
  alert,
  communityPet,
  deviceConfig,
  LUNA,
} from '../test-utils/fixtures';

const NOW = Date.parse('2026-12-22T12:00:00Z');
const ago = (seconds: number) => new Date(NOW - seconds * 1000).toISOString();

describe('formatAgo', () => {
  it.each([
    [0, 'just now'],
    [4, 'just now'],
    [5, '5 s ago'],
    [59, '59 s ago'],
    [60, '1 min ago'],
    [59 * 60, '59 min ago'],
    [60 * 60, '1 h ago'],
    [47 * 3600, '47 h ago'],
  ])('%i s old is "%s"', (seconds, expected) => {
    expect(formatAgo(ago(seconds), NOW)).toBe(expected);
  });

  it('shows the date from 48 hours on', () => {
    expect(formatAgo(ago(72 * 3600), NOW)).toMatch(/^2026-12-(18|19|20)$/);
  });

  it('treats a time slightly in the future as now', () => {
    expect(formatAgo(ago(-30), NOW)).toBe('just now');
  });

  it.each([null, undefined, '', 'yesterday'])('has no age for %p', value => {
    expect(formatAgo(value, NOW)).toBe('—');
  });
});

it('formats dates in local time', () => {
  const local = new Date(2026, 0, 5, 9, 3, 7);
  expect(formatDateTime(local.toISOString())).toBe('2026-01-05 09:03:07');
  expect(formatDateTime('nope')).toBe('—');
  // Not the epoch.
  expect(formatDateTime(null)).toBe('—');
});

it('formats battery percentages', () => {
  expect(formatBattery(81.6)).toBe('82 %');
  expect(formatBattery(0)).toBe('0 %');
  expect(formatBattery(null)).toBe('—');
  expect(formatBattery(undefined)).toBe('—');
});

it('warns about a low battery from the reading or the tier', () => {
  expect(isLowBattery(21)).toBe(false);
  expect(isLowBattery(20)).toBe(true);
  expect(isLowBattery(null)).toBe(false);
  // Hysteresis: the backend still calls 22 % low.
  expect(isLowBattery(22, 'low')).toBe(true);
  expect(isLowBattery(null, 'critical')).toBe(true);
});

it('describes the battery by the worse of its reading and its tier', () => {
  expect(batteryLevel(21)).toBe('normal');
  expect(batteryLevel(20)).toBe('low');
  expect(batteryLevel(10)).toBe('critical');
  // The tier has hysteresis, or has not caught up yet.
  expect(batteryLevel(12, 'critical')).toBe('critical');
  expect(batteryLevel(9, 'low')).toBe('critical');
  expect(batteryLevel(null, 'low')).toBe('low');

  expect(formatBatteryStatus(82.4)).toBe('Battery 82 %');
  expect(formatBatteryStatus(15, 'low')).toBe('Low battery 15 %');
  expect(formatBatteryStatus(8, 'low')).toBe('Critical battery 8 %');
  expect(formatBatteryStatus(null)).toBe('Battery —');
});

it('formats distances', () => {
  expect(formatDistance(0)).toBe('0 m');
  expect(formatDistance(849.6)).toBe('850 m');
  // Not "1000 m".
  expect(formatDistance(999.7)).toBe('1.00 km');
  expect(formatDistance(4249)).toBe('4.25 km');
  expect(formatDistance(12_345)).toBe('12.3 km');
  expect(formatDistance(null)).toBe('—');
});

it('formats speeds in km/h', () => {
  expect(formatSpeed(0)).toBe('0.0 km/h');
  expect(formatSpeed(1.5)).toBe('5.4 km/h');
  expect(formatSpeed(null)).toBe('—');
});

it.each([
  [0, '0 s'],
  [35_000, '35 s'],
  [240_000, '4 min'],
  [250_000, '4 min 10 s'],
  [7_500_000, '2 h 5 min'],
  [47 * 3_600_000, '47 h'],
  [76 * 3_600_000, '3 d 4 h'],
  [-1, '—'],
  [null, '—'],
])('formats a duration of %p ms as "%s"', (ms, expected) => {
  expect(formatDuration(ms)).toBe(expected);
});

it('formats the time left to the minute', () => {
  expect(formatRemaining(23 * 3600_000 + 59 * 60_000 + 20_000)).toBe(
    '23 h 59 min',
  );
  expect(formatRemaining(24 * 3600_000 - 1)).toBe('24 h');
  expect(formatRemaining(59_000)).toBe('less than a minute');
  expect(formatRemaining(-5)).toBe('less than a minute');
});

it('names the alert types, also the ones added later', () => {
  expect(formatAlertType('exited_safe_zone')).toBe('Left safe zone');
  expect(formatAlertType('critical_battery')).toBe('Critical battery');
  expect(formatAlertType('lost_pet')).toBe('Lost pet');
});

it('orders alerts by when they happened, then by when they were stored', () => {
  const at = (id: string, recorded_at: string, created_at: string) =>
    alert(id, LUNA, { recorded_at, created_at });
  const ids = [
    at('old', '2026-12-22T09:00:00Z', '2026-12-22T11:00:00Z'),
    at('first', '2026-12-22T10:00:00Z', '2026-12-22T10:00:01Z'),
    at('second', '2026-12-22T10:00:00Z', '2026-12-22T10:00:02Z'),
  ]
    .sort(compareAlerts)
    .map(({ id }) => id);
  expect(ids).toEqual(['second', 'first', 'old']);
});

it('merges replies about the same pet into its latest version', () => {
  const before = communityPet('p1', 'Toby', {
    recorded_at: '2026-12-22T10:00:00Z',
  });
  const after = { ...before, recorded_at: '2026-12-22T10:01:00Z' };
  const kira = communityPet('p2', 'Kira');
  expect(mergeCommunityPets([[before, kira], [after]])).toEqual([after, kira]);
  expect(mergeCommunityPets([[after], [before]])).toEqual([after]);
  expect(mergeCommunityPets([])).toEqual([]);
});

it('names the tracking modes', () => {
  expect(formatTrackingMode('normal')).toBe('Normal');
  expect(formatTrackingMode('live')).toBe('Live');
  expect(formatTrackingMode('eco')).toBe('Eco');
});

describe('isDeviceOnline', () => {
  const normal = deviceConfig(LUNA);
  const live = deviceConfig(LUNA, { tracking_mode: 'live' });
  const eco = deviceConfig(LUNA, { tracking_mode: 'eco' });

  it('expects a fix as often as the mode reports', () => {
    expect(effectiveIntervalSeconds(live)).toBe(30);
    expect(effectiveIntervalSeconds(eco)).toBe(900);
    // A resting collar in normal mode backs off to the stationary maximum.
    expect(effectiveIntervalSeconds(normal)).toBe(1800);
  });

  it.each([
    // max(2 * interval, 10 min), inclusive, like the backend's `online`.
    ['live', live, 600],
    ['eco', eco, 1800],
    ['normal', normal, 3600],
  ])('in %s mode', (_mode, config, limit) => {
    expect(isDeviceOnline(ago(limit), config, NOW)).toBe(true);
    expect(isDeviceOnline(ago(limit + 1), config, NOW)).toBe(false);
  });

  it('is offline without a fix, online with one from the near future', () => {
    expect(isDeviceOnline(null, normal, NOW)).toBe(false);
    expect(isDeviceOnline(undefined, normal, NOW)).toBe(false);
    expect(isDeviceOnline(ago(-60), normal, NOW)).toBe(true);
  });
});

it('a lost report stops counting when it expires', () => {
  const lost = (lost_expires_at: string | null, is_lost = true) =>
    isDeviceLost({ is_lost, lost_expires_at }, NOW);
  expect(lost(ago(-60))).toBe(true);
  expect(lost(null)).toBe(true);
  expect(lost(ago(1))).toBe(false);
  expect(lost(null, false)).toBe(false);
});
