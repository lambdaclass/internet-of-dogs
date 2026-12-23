// REST client for the internet-of-dogs API (`/api/v1`).
//
// Every call resolves with the parsed JSON body (or null for 204 No Content)
// and rejects with an ApiError carrying the HTTP status, the server's
// `{"error": "..."}` message when there is one, and the seconds of a
// `Retry-After` header (`retryAfter`, null without one).
//
// The owner session travels in the `pt_session` cookie (HttpOnly). Browsers
// get it from Sign in with Google / Apple, which is a page navigation through
// `/api/v1/auth/oauth/:provider/start` and the server's callback (see
// auth.js), not a call of this client, or from `demoLogin` in DEMO_MODE.
// Requests are sent with same-origin credentials and the session token
// itself is never handled by this code.

export class ApiError extends Error {
  constructor(status, message, path, { retryAfter = null } = {}) {
    super(message);
    this.name = "ApiError";
    this.status = status;
    this.path = path;
    /** Whole seconds to wait before trying again, from `Retry-After`; null when absent. */
    this.retryAfter = retryAfter;
  }
}

/** The delay of a `Retry-After: <seconds>` header (this API never sends dates), or null. */
function retryAfterSeconds(response) {
  const raw = response.headers.get("retry-after")?.trim() ?? "";
  return /^\d+$/.test(raw) ? Number.parseInt(raw, 10) : null;
}

let unauthorizedHandler = null;

/**
 * Register a callback for any `401` response (for example an expired or
 * revoked session). It runs before the request rejects; callers still get
 * the ApiError.
 */
export function onUnauthorized(handler) {
  unauthorizedHandler = typeof handler === "function" ? handler : null;
}

async function request(method, path, body, headers = {}) {
  const init = { method, credentials: "same-origin", headers: { Accept: "application/json", ...headers } };
  if (body !== undefined) {
    init.headers["Content-Type"] = "application/json";
    init.body = JSON.stringify(body);
  }

  let response;
  try {
    response = await fetch(path, init);
  } catch {
    throw new ApiError(0, "Network error: the server is unreachable", path);
  }
  if (response.status === 204) return null;

  let data = null;
  const text = await response.text();
  if (text) {
    try {
      data = JSON.parse(text);
    } catch {
      data = null;
    }
  }
  if (!response.ok) {
    const message =
      data && typeof data.error === "string" && data.error
        ? data.error
        : `${method} ${path} returned HTTP ${response.status}`;
    const error = new ApiError(response.status, message, path, { retryAfter: retryAfterSeconds(response) });
    if (response.status === 401 && unauthorizedHandler) {
      try {
        unauthorizedHandler(error);
      } catch {
        // A failing hook must not hide the original error from the caller.
      }
    }
    throw error;
  }
  return data;
}

const report = (id) => `/api/v1/community/reports/${encodeURIComponent(id)}`;
/** The header that proves who posted a report without an account. */
const manageHeaders = (token) => (token ? { "X-Management-Token": token } : {});
const device = (id) => `/api/v1/devices/${encodeURIComponent(id)}`;
const zone = (id, zoneId) => `${device(id)}/safe-zones/${encodeURIComponent(zoneId)}`;

export const api = {
  // Owner session
  me: () => request("GET", "/api/v1/auth/me"),
  /**
   * Update the signed-in owner's profile. Only `community_handle` is editable:
   * a string sets the optional public handle, `null` clears it. Resolves with
   * the same `{owner, demo_mode}` shape as `me()`.
   */
  patchMe: (patch) => request("PATCH", "/api/v1/auth/me", patch),
  logout: () => request("POST", "/api/v1/auth/logout"),
  /** `{providers, demo_mode, dev_auth_enabled}`: the configured sign-in providers. */
  providers: () => request("GET", "/api/v1/auth/providers"),
  /** 200 only while the server runs with DEMO_MODE=true, 404 otherwise. */
  demoAccounts: () => request("GET", "/api/v1/auth/demo-accounts"),
  /**
   * DEMO_MODE only: sign in to a seeded `@demo.local` account by email, without
   * a password. Resolves with `{owner, session_token}`; the server sets the cookie.
   */
  demoLogin: (email) => request("POST", "/api/v1/auth/demo-login", { email }),

  // Community Lost & Found: public, with or without a session
  /** `{reports, lost_pets}`: active reports, and pets reported lost with a collar. */
  listReports: (limit) => request("GET", `/api/v1/community/reports?limit=${limit}`),
  /** `{report}` with its contact details, updates and `can_manage`. */
  getReport: (id, token = null) => request("GET", report(id), undefined, manageHeaders(token)),
  /** Resolves with `{report, management_token}`; the token is only there without a session. */
  createReport: (body) => request("POST", "/api/v1/community/reports", body),
  resolveReport: (id, token = null) => request("POST", `${report(id)}/resolve`, undefined, manageHeaders(token)),
  /** `body.kind` is `comment`, `sighting` or `match_link`. */
  addReportUpdate: (id, body) => request("POST", `${report(id)}/updates`, body),
  flagReport: (id) => request("POST", `${report(id)}/flag`),

  // Devices
  listDevices: () => request("GET", "/api/v1/devices"),
  createDevice: (name, hardwareId) =>
    request("POST", "/api/v1/devices", { name, hardware_id: hardwareId }),
  deleteDevice: (id) => request("DELETE", device(id)),
  rotateToken: (id) => request("POST", `${device(id)}/rotate-token`),
  patchSharing: (id, patch) => request("PATCH", `${device(id)}/sharing`, patch),
  /**
   * Report a pet lost (or renew an active report). `body` may set
   * `ttl_hours` (1..168, server default 24). Resolves with the device.
   */
  markLost: (id, body = {}) => request("POST", `${device(id)}/lost`, body),
  /** Mark a pet as found: clears the lost report. Resolves with the device. */
  clearLost: (id) => request("DELETE", `${device(id)}/lost`),
  /** Pin a pet to the top of the owner's list, or unpin it. Resolves with the device. */
  setFavorite: (id, isFavorite) =>
    request("PATCH", `${device(id)}/favorite`, { is_favorite: Boolean(isFavorite) }),
  /**
   * Ask the collar to ring. The server only records the request: resolves with
   * `{device, ring_requested_at, delivery: "queued", cooldown_seconds}`, which
   * says nothing about whether the collar has rung. Rejects with a 429
   * ApiError (see `retryAfter`) while the previous request cools down.
   */
  ringDevice: (id) => request("POST", `${device(id)}/ring`),

  // Tracking configuration
  getConfig: (id) => request("GET", `${device(id)}/config`),
  patchConfig: (id, patch) => request("PATCH", `${device(id)}/config`, patch),

  // Safe zones
  listZones: (id) => request("GET", `${device(id)}/safe-zones`),
  createZone: (id, body) => request("POST", `${device(id)}/safe-zones`, body),
  patchZone: (id, zoneId, patch) => request("PATCH", zone(id, zoneId), patch),
  deleteZone: (id, zoneId) => request("DELETE", zone(id, zoneId)),

  // Telemetry
  latest: (id) => request("GET", `${device(id)}/latest`),
  history: (id, { from, to, limit }) => {
    const query = new URLSearchParams();
    if (from) query.set("from", from);
    if (to) query.set("to", to);
    if (limit) query.set("limit", String(limit));
    return request("GET", `${device(id)}/history?${query}`);
  },

  // Alerts
  alerts: (id, limit) =>
    request("GET", `${device(id)}/alerts?${new URLSearchParams({ limit: String(limit) })}`),
  ackAlert: (id, alertId) =>
    request("POST", `${device(id)}/alerts/${encodeURIComponent(alertId)}/ack`),

  // Community map: other owners' pets, sanitized by the server.
  listCommunityPets: ({ lostOnly = false, limit = 200, bbox = null } = {}) => {
    const query = new URLSearchParams({ limit: String(limit) });
    if (lostOnly) query.set("lost_only", "true");
    if (bbox) {
      query.set("min_lat", String(bbox.minLat));
      query.set("max_lat", String(bbox.maxLat));
      query.set("min_lng", String(bbox.minLng));
      query.set("max_lng", String(bbox.maxLng));
    }
    return request("GET", `/api/v1/community/pets?${query}`);
  },
};
