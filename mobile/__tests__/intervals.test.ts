import {
  formatIntervalBounds,
  INTERVAL_FIELDS,
  intervalChanges,
  type IntervalDraft,
} from '../src/domain/intervals';
import { DEVICE_CONFIG_BOUNDS } from '../src/domain/limits';
import { deviceConfig, LUNA } from '../test-utils/fixtures';

/** 300 s normal, 30 s live, 900 s eco, 1800 s and 25 m at rest. */
const CONFIG = deviceConfig(LUNA);
const patch = (draft: IntervalDraft) => intervalChanges(CONFIG, draft).patch;
const error = (draft: IntervalDraft) => intervalChanges(CONFIG, draft).error;

it('has only what changed', () => {
  expect(patch({})).toEqual({});
  expect(patch({ normal_interval_s: '300', eco_interval_s: '0900' })).toEqual(
    {},
  );
  expect(patch({ normal_interval_s: ' 600 ', live_interval_s: '30' })).toEqual({
    normal_interval_s: 600,
  });
});

it.each(INTERVAL_FIELDS)('takes %s within the limits of the server', field => {
  const [min, max] = DEVICE_CONFIG_BOUNDS[field];
  // Wide enough for either limit of the others.
  const config = {
    ...CONFIG,
    live_interval_s: 15,
    normal_interval_s: field === 'live_interval_s' ? 300 : 60,
    eco_interval_s: 7200,
    stationary_max_interval_s: 7200,
  };
  const change = (value: number) =>
    intervalChanges(config, { [field]: String(value) });
  expect(change(min).error).toBeNull();
  expect(change(max).error).toBeNull();
  for (const outside of [min - 1, max + 1]) {
    expect(change(outside)).toMatchObject({
      patch: null,
      error: expect.stringContaining(formatIntervalBounds(field)),
      fields: [field],
    });
  }
});

it.each(['', ' ', 'abc', '12.5', '-60', '1e3', '0x64', '６０'])(
  'refuses %j, which is not a whole number',
  text => {
    expect(error({ normal_interval_s: text })).toBe(
      'Normal interval must be a whole number, 60–3600 s.',
    );
  },
);

it.each<[IntervalDraft, string]>([
  [
    { live_interval_s: '120', normal_interval_s: '60' },
    'Live interval must not be longer than the normal interval.',
  ],
  [
    { normal_interval_s: '901' },
    'Normal interval must not be longer than the eco interval.',
  ],
  [
    { stationary_max_interval_s: '299' },
    'Normal interval must not be longer than the resting interval.',
  ],
])('keeps the order that the server wants: %j', (draft, message) => {
  expect(error(draft)).toBe(message);
});

it('takes equal intervals, and an order that only the whole draft has', () => {
  expect(patch({ normal_interval_s: '900' })).toEqual({
    normal_interval_s: 900,
  });
  expect(
    patch({
      normal_interval_s: '3600',
      eco_interval_s: '3600',
      stationary_max_interval_s: '3600',
    }),
  ).toEqual({
    normal_interval_s: 3600,
    eco_interval_s: 3600,
    stationary_max_interval_s: 3600,
  });
});
