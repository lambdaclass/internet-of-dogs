import { RING_COOLDOWN_SECONDS } from '../src/domain/limits';
import { byNewest, ringReadyAt } from '../src/domain/pets';
import { device, LUNA, REX } from '../test-utils/fixtures';

const NOW = Date.parse('2026-12-23T12:00:00Z');
const at = (seconds: number) => new Date(NOW + seconds * 1000).toISOString();

it('orders pets newest first, then by id, whatever their favorites', () => {
  const luna = device(LUNA, 'Luna');
  const rex = device(REX, 'Rex', { is_favorite: true });
  const milo = device('00000000-0000-4000-8000-000000000001', 'Milo', {
    created_at: '2026-12-02T10:00:00Z',
  });
  expect([rex, luna, milo].sort(byNewest)).toEqual([milo, luna, rex]);
  expect(byNewest(luna, luna)).toBe(0);
});

describe('ringReadyAt', () => {
  it('matches the cooldown of the backend', () => {
    // Domain.Device.ring_cooldown_seconds/0
    expect(RING_COOLDOWN_SECONDS).toBe(15);
  });

  it.each([
    ['never', null, 0],
    ['just now', at(0), NOW + 15_000],
    ['5 s ago', at(-5), NOW + 10_000],
    ['a cooldown ago', at(-15), 0],
    ['long ago', at(-3600), 0],
    // The server's clock may be slightly ahead of the phone's.
    ['slightly ahead', at(4), NOW + 15_000],
    ['a cooldown ahead', at(15), NOW + 15_000],
    // Further ahead it says nothing about the last ring.
    ['far ahead', at(16), 0],
    ['not a time', 'yesterday', 0],
  ])('%s', (_when, requestedAt, readyAt) => {
    expect(ringReadyAt(requestedAt, NOW)).toBe(readyAt);
  });
});
