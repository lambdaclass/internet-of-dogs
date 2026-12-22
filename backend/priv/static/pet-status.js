// What a pet's card, map card and detail sheet say about it: battery,
// connection, proximity, safe zone, power mode, lost report and ring
// cooldown, plus the tracking intervals sent to the collar.
//
// Pure functions of API data and the clock: no DOM and no requests. They
// return plain strings and numbers, which callers render with `textContent`.

import { distanceMeters, formatAgo, formatDuration, isFiniteNumber, timeOf } from "./format.js";

// Lost report ------------------------------------------------------------------------

/**
 * Reported lost and the report has not expired. An expired report still has
 * `is_lost: true`, but the server no longer shows the pet as lost.
 */
export function isActivelyLost(device, now = Date.now()) {
  if (device?.is_lost !== true) return false;
  return !device.lost_expires_at || timeOf(device.lost_expires_at) > now;
}

/** "idle" (not reported lost) | "active" | "expired" */
export function lostState(device, now = Date.now()) {
  if (device?.is_lost !== true) return "idle";
  return isActivelyLost(device, now) ? "active" : "expired";
}

/** Time left, rounded to the minute: "23 h 59 min", "45 min". */
export function formatRemaining(ms) {
  if (!Number.isFinite(ms) || ms <= 0) return "a moment";
  if (ms < 60_000) return "less than a minute";
  return formatDuration(Math.round(ms / 60_000) * 60_000);
}

// Battery ----------------------------------------------------------------------------

// The thresholds of InternetOfDogs.Domain.Battery.
const BATTERY_LOW_PCT = 20;
const BATTERY_CRITICAL_PCT = 10;
const BATTERY_LEVELS = ["normal", "low", "critical"];
const BATTERY_LABELS = { normal: "Normal", low: "Low", critical: "Critical" };

/**
 * `{pct, level, label}`. `pct` comes from the latest fix, or is null when
 * unknown; `level` is the worse of it and the server's tier (which has
 * hysteresis), or null for a collar that has never reported.
 */
export function batteryStatus(latest, tier) {
  const pct = isFiniteNumber(latest?.battery_pct) ? Math.min(100, Math.max(0, Math.round(latest.battery_pct))) : null;
  // A new device has the tier "normal" before its battery was ever measured.
  if (pct === null && !latest) return { pct: null, level: null, label: "Unknown" };
  const fromPct = pct === null ? 0 : pct <= BATTERY_CRITICAL_PCT ? 2 : pct <= BATTERY_LOW_PCT ? 1 : 0;
  const level = BATTERY_LEVELS[Math.max(fromPct, BATTERY_LEVELS.indexOf(tier))];
  return { pct, level, label: pct === null ? BATTERY_LABELS[level] : `${pct}%` };
}

// Connection -------------------------------------------------------------------------

// The rule of InternetOfDogs.Domain.Admin.operational_status/3, so owners and
// platform admins see the same status for a collar.
const ONLINE_FACTOR = 2;
const ONLINE_FLOOR_S = 600;
const STALE_FACTOR = 6;
const STALE_FLOOR_S = 3600;
/** Factory defaults (DeviceConfig.default/1), for a device listed without a configuration. */
const DEFAULT_CONFIG = {
  tracking_mode: "normal",
  live_interval_s: 30,
  normal_interval_s: 300,
  eco_interval_s: 900,
  stationary_max_interval_s: 1800,
};

const CONNECTION_LABELS = { online: "Online", stale: "Stale", offline: "Offline", never_seen: "Never seen" };

/**
 * How often the collar is expected to report, in seconds. A resting collar
 * backs off up to `stationary_max_interval_s` outside Live and Power Saving.
 */
export function effectiveIntervalS(config) {
  const c = { ...DEFAULT_CONFIG, ...config };
  if (c.tracking_mode === "live") return c.live_interval_s;
  if (c.tracking_mode === "eco") return c.eco_interval_s;
  return Math.max(c.normal_interval_s, c.stationary_max_interval_s);
}

/** `{key, label}`: "online" | "stale" | "offline" | "never_seen". */
export function connectionStatus(latest, config, now = Date.now()) {
  const recordedAt = latest ? timeOf(latest.recorded_at) : NaN;
  let key = "never_seen";
  if (Number.isFinite(recordedAt)) {
    // Whole seconds on each side, like the server; a fix in the future has age 0.
    const ageS = Math.max(0, Math.floor(now / 1000) - Math.floor(recordedAt / 1000));
    const effectiveS = effectiveIntervalS(config);
    if (ageS <= Math.max(ONLINE_FACTOR * effectiveS, ONLINE_FLOOR_S)) key = "online";
    else if (ageS <= Math.max(STALE_FACTOR * effectiveS, STALE_FLOOR_S)) key = "stale";
    else key = "offline";
  }
  return { key, label: CONNECTION_LABELS[key] };
}

/** "Updated 18 s ago" | "Never seen" */
export const lastSeenLabel = (latest) => (latest ? `Updated ${formatAgo(latest.recorded_at)}` : "Never seen");

// Proximity and safe zones -----------------------------------------------------------

/** Pets this close to the browser's own position are "Nearby". */
export const NEARBY_M = 100;

/** "340 m", "1.8 km", "12 km" */
export function formatProximity(meters) {
  if (meters < 999.5) return `${Math.round(meters)} m`;
  const km = meters / 1000;
  return `${km < 9.95 ? km.toFixed(1) : Math.round(km)} km`;
}

/**
 * How far a pet's latest fix is from the browser's own position:
 * `{key: "nearby" | "away", distance_m, label}`, or null unless both are known.
 */
export function proximityStatus(latest, position) {
  if (!latest || !position) return null;
  const distance_m = distanceMeters(position.latitude, position.longitude, latest.latitude, latest.longitude);
  if (!Number.isFinite(distance_m)) return null;
  const text = formatProximity(distance_m);
  return distance_m <= NEARBY_M
    ? { key: "nearby", distance_m, label: `Nearby · ${text}` }
    : { key: "away", distance_m, label: `${text} away` };
}

/**
 * The safe zone line of a pet: `{key: "inside" | "outside", label}`, or null
 * without a fix or an active zone. `zones` is zone id -> `{zone}` and
 * `statuses` is zone id -> `{inside, distance_m}`, for active zones only.
 */
export function zoneSummary(zones, statuses) {
  let inside = null;
  let known = 0;
  for (const [zoneId, status] of statuses) {
    const zone = zones.get(zoneId)?.zone;
    if (!zone) continue;
    known++;
    // Zones can overlap: name the one whose center (or edge) is closest.
    if (status.inside && (!inside || status.distance_m < inside.distance_m)) {
      inside = { name: zone.name, distance_m: status.distance_m };
    }
  }
  if (known === 0) return null;
  return inside
    ? { key: "inside", label: `In ${inside.name}` }
    : { key: "outside", label: known === 1 ? "Outside safe zone" : "Outside safe zones" };
}

// Power mode -------------------------------------------------------------------------

/**
 * The tracking mode as owners see it. The collar's middle mode has no name of
 * its own in this app: it is Power Saving turned off.
 */
export function powerStatus(device, now = Date.now()) {
  if (isActivelyLost(device, now)) return { key: "lost", label: "Live · Lost" };
  switch (device?.config?.tracking_mode) {
    case "eco":
      return { key: "saving", label: "Power Saving" };
    case "live":
      return { key: "live", label: "Live" };
    case "normal":
      return { key: "standard", label: "Power Saving: Off" };
    default:
      return null;
  }
}

// Ring requests ----------------------------------------------------------------------

export const RING_COOLDOWN_S = 15;
export const RING_QUEUED_TEXT = "Ring requested — queued for the collar's next check-in";

/**
 * When a pet last rung at `ringRequestedAt` may ring again, in epoch ms, or 0
 * if it already can. Like the server, a time slightly ahead of this clock
 * counts as "just now", and one further ahead than a cooldown is ignored.
 */
export function ringReadyAt(ringRequestedAt, now = Date.now()) {
  const requestedAt = ringRequestedAt ? timeOf(ringRequestedAt) : NaN;
  const cooldownMs = RING_COOLDOWN_S * 1000;
  if (!Number.isFinite(requestedAt) || requestedAt - now > cooldownMs) return 0;
  const readyAt = Math.min(requestedAt, now) + cooldownMs;
  return readyAt > now ? readyAt : 0;
}

// Tracking intervals -----------------------------------------------------------------

export const LIVE_INTERVAL = { key: "live_interval_s", label: "Lost / Live", min: 15, max: 300 };
export const SAVING_INTERVAL = { key: "eco_interval_s", label: "Power Saving", min: 300, max: 7200 };

/**
 * The `PATCH /config` body that sets the two intervals the app exposes, with
 * the hidden ones moved only as far as the server's rules need:
 * `live <= normal <= eco` and `normal <= stationary_max`. `live` and `eco`
 * must be within their own bounds. Empty when nothing changes.
 */
export function intervalsPatch(config, live, eco) {
  const normal = Math.max(live, Math.min(config.normal_interval_s, eco));
  const next = {
    live_interval_s: live,
    normal_interval_s: normal,
    eco_interval_s: eco,
    stationary_max_interval_s: Math.max(config.stationary_max_interval_s, normal),
  };
  return Object.fromEntries(
    Object.entries(next).filter(([key, value]) => isFiniteNumber(value) && value !== config[key]),
  );
}

// Order ------------------------------------------------------------------------------

/** The order of `GET /api/v1/devices`: newest first, then by id. */
export function byNewest(a, b) {
  return (timeOf(b.created_at) || 0) - (timeOf(a.created_at) || 0) || (a.id < b.id ? -1 : a.id > b.id ? 1 : 0);
}
