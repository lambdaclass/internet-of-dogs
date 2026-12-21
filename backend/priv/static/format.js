// Formatting and geometry helpers shared by the internet-of-dogs modules.
//
// Everything here returns plain strings or numbers; callers render them with
// `textContent`, never as HTML.

export const pad = (n) => String(n).padStart(2, "0");

export const timeOf = (iso) => Date.parse(iso);

export const isFiniteNumber = (value) => typeof value === "number" && Number.isFinite(value);

export function formatTime(iso) {
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) return iso == null ? "—" : String(iso);
  return (
    `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())} ` +
    `${pad(date.getHours())}:${pad(date.getMinutes())}:${pad(date.getSeconds())}`
  );
}

export function formatAgo(iso) {
  const seconds = Math.round((Date.now() - timeOf(iso)) / 1000);
  if (!Number.isFinite(seconds)) return "—";
  if (seconds < 5) return "just now";
  if (seconds < 60) return `${seconds} s ago`;
  const minutes = Math.round(seconds / 60);
  if (minutes < 60) return `${minutes} min ago`;
  const hours = Math.round(minutes / 60);
  if (hours < 48) return `${hours} h ago`;
  return formatTime(iso).slice(0, 10);
}

export function formatDistance(meters) {
  if (!isFiniteNumber(meters)) return "—";
  if (meters < 1000) return `${Math.round(meters)} m`;
  return `${(meters / 1000).toFixed(meters < 10_000 ? 2 : 1)} km`;
}

export function formatLatLng(lat, lng, digits = 6) {
  if (!isFiniteNumber(lat) || !isFiniteNumber(lng)) return "—";
  return `${lat.toFixed(digits)}, ${lng.toFixed(digits)}`;
}

export function formatCoordinates(point) {
  return point ? formatLatLng(point.latitude, point.longitude) : "—";
}

export function formatBattery(point) {
  return point && isFiniteNumber(point.battery_pct) ? `${point.battery_pct}%` : "—";
}

export function formatKmh(mps) {
  return isFiniteNumber(mps) ? `${(mps * 3.6).toFixed(1)} km/h` : "—";
}

export function formatSpeed(point) {
  if (!point || !isFiniteNumber(point.speed_mps)) return "—";
  return `${point.speed_mps.toFixed(1)} m/s (${(point.speed_mps * 3.6).toFixed(1)} km/h)`;
}

export function formatAccuracy(point) {
  return point && isFiniteNumber(point.accuracy_m) ? `±${point.accuracy_m.toFixed(1)} m` : "—";
}

/** "35 s", "4 min 10 s", "2 h 5 min", "3 d 4 h". */
export function formatDuration(ms) {
  if (!isFiniteNumber(ms) || ms < 0) return "—";
  const totalSeconds = Math.round(ms / 1000);
  if (totalSeconds < 60) return `${totalSeconds} s`;
  const minutes = Math.floor(totalSeconds / 60);
  const seconds = totalSeconds % 60;
  if (minutes < 60) return seconds ? `${minutes} min ${seconds} s` : `${minutes} min`;
  const hours = Math.floor(minutes / 60);
  const restMinutes = minutes % 60;
  if (hours < 48) return restMinutes ? `${hours} h ${restMinutes} min` : `${hours} h`;
  const days = Math.floor(hours / 24);
  const restHours = hours % 24;
  return restHours ? `${days} d ${restHours} h` : `${days} d`;
}

/** Reporting interval: "30s", "5 min", "1 h 30 min". */
export function formatInterval(value) {
  if (!isFiniteNumber(value) || value <= 0) return "—";
  const seconds = Math.round(value);
  if (seconds < 60) return `${seconds}s`;
  if (seconds < 3600) {
    const minutes = Math.floor(seconds / 60);
    const rest = seconds % 60;
    return rest ? `${minutes} min ${rest}s` : `${minutes} min`;
  }
  const hours = Math.floor(seconds / 3600);
  const minutes = Math.round((seconds % 3600) / 60);
  return minutes ? `${hours} h ${minutes} min` : `${hours} h`;
}

/** Value for an `<input type="datetime-local">` in the browser's time zone. */
export function toLocalInputValue(ms) {
  const date = new Date(ms);
  if (Number.isNaN(date.getTime())) return "";
  return (
    `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())}` +
    `T${pad(date.getHours())}:${pad(date.getMinutes())}`
  );
}

/** Great-circle (Haversine) distance in meters. */
export function distanceMeters(lat1, lng1, lat2, lng2) {
  const toRad = Math.PI / 180;
  const dLat = (lat2 - lat1) * toRad;
  const dLng = (lng2 - lng1) * toRad;
  const a =
    Math.sin(dLat / 2) ** 2 +
    Math.cos(lat1 * toRad) * Math.cos(lat2 * toRad) * Math.sin(dLng / 2) ** 2;
  return 2 * 6_371_008.8 * Math.asin(Math.min(1, Math.sqrt(a)));
}

/**
 * Summary of a route given its fixes sorted oldest first. The average speed is
 * distance over elapsed time; the maximum comes from the speeds the collar
 * reported (null when it reported none).
 */
export function routeStats(points) {
  let distance = 0;
  let maxSpeed = null;
  for (let i = 0; i < points.length; i++) {
    const point = points[i];
    if (i > 0) {
      const prev = points[i - 1];
      distance += distanceMeters(prev.latitude, prev.longitude, point.latitude, point.longitude);
    }
    if (isFiniteNumber(point.speed_mps) && (maxSpeed === null || point.speed_mps > maxSpeed)) {
      maxSpeed = point.speed_mps;
    }
  }
  const duration =
    points.length > 1
      ? timeOf(points[points.length - 1].recorded_at) - timeOf(points[0].recorded_at)
      : 0;
  return {
    count: points.length,
    distance_m: distance,
    duration_ms: Number.isFinite(duration) ? Math.max(0, duration) : 0,
    avg_mps: duration > 0 ? distance / (duration / 1000) : null,
    max_mps: maxSpeed,
  };
}
