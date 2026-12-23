/**
 * The order of the pets and the cooldown of their ring requests. Pure; the
 * rules follow the web dashboard's `backend/priv/static/pet-status.js`.
 */

import { RING_COOLDOWN_SECONDS } from './limits';
import type { Device, Rfc3339 } from './types';

/**
 * Newest first, then by id: the order of `GET /api/v1/devices` without its
 * favorites, so a pet keeps its place when it becomes one.
 */
export function byNewest(
  a: Pick<Device, 'id' | 'created_at'>,
  b: Pick<Device, 'id' | 'created_at'>,
): number {
  const age = Date.parse(b.created_at) - Date.parse(a.created_at);
  if (age !== 0) {
    return age;
  }
  return a.id < b.id ? -1 : a.id > b.id ? 1 : 0;
}

/** The server only records the request, so never say that the collar rings. */
export const RING_QUEUED_TEXT =
  "Ring requested — queued for the collar's next check-in";

/**
 * When a collar last asked to ring at `requestedAt` may be asked again (epoch
 * ms), or `0` if it already can. Like on the server, a time slightly ahead of
 * this clock is "just now", and one further ahead than a cooldown is ignored.
 */
export function ringReadyAt(
  requestedAt: Rfc3339 | null,
  now: number = Date.now(),
): number {
  const requested = Date.parse(requestedAt ?? '');
  const cooldown = RING_COOLDOWN_SECONDS * 1000;
  if (Number.isNaN(requested) || requested - now > cooldown) {
    return 0;
  }
  const readyAt = Math.min(requested, now) + cooldown;
  return readyAt > now ? readyAt : 0;
}
