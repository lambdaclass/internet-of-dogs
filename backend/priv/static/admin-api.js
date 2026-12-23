// REST client for the platform admin console (`/admin`).
//
// Covers the owner session routes the console needs (`/api/v1/auth/*`) and
// every platform admin route (`/api/v1/admin/*`). Every call resolves with
// the parsed JSON body (or null for 204 No Content) and rejects with an
// AdminApiError carrying the HTTP status and the server's
// `{"error": "..."}` message.
//
// The session travels in the HttpOnly `pt_session` cookie, set by Sign in with
// Google / Apple (a page navigation, see auth.js) or by `demoLogin` in
// DEMO_MODE, so requests use same-origin credentials and no token is ever
// handled here. The server
// checks the admin role on every admin request (401 without a session, 403
// for an owner who is not an admin) and rejects cross-origin cookie writes,
// so this client holds no authorization logic of its own.

export class AdminApiError extends Error {
  constructor(status, message, { method, path } = {}) {
    super(message);
    this.name = "AdminApiError";
    this.status = status;
    this.method = method;
    this.path = path;
  }

  /** No session, or it expired or was revoked. */
  get unauthenticated() {
    return this.status === 401;
  }

  /** Signed in, but not a platform admin (or no longer one). */
  get forbidden() {
    return this.status === 403;
  }

  /** The request was refused because of the current state (e.g. the last admin). */
  get conflict() {
    return this.status === 409;
  }

  get network() {
    return this.status === 0;
  }
}

async function request(method, path, { query, body } = {}) {
  const url = query ? `${path}?${toQuery(query)}` : path;
  const init = { method, credentials: "same-origin", cache: "no-store", headers: { Accept: "application/json" } };
  if (body !== undefined) {
    init.headers["Content-Type"] = "application/json";
    init.body = JSON.stringify(body);
  }

  let response;
  try {
    response = await fetch(url, init);
  } catch {
    throw new AdminApiError(0, "Network error: the server is unreachable", { method, path });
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
    throw new AdminApiError(response.status, message, { method, path });
  }
  return data;
}

/** Query string from an object, leaving out empty, null and false values. */
function toQuery(params) {
  const query = new URLSearchParams();
  for (const [key, value] of Object.entries(params)) {
    if (value === undefined || value === null || value === "" || value === false) continue;
    query.set(key, String(value));
  }
  return query.toString();
}

const ADMIN = "/api/v1/admin";
const owner = (id) => `${ADMIN}/owners/${encodeURIComponent(id)}`;
const device = (id) => `${ADMIN}/devices/${encodeURIComponent(id)}`;
const delivery = (id) => `${ADMIN}/deliveries/${encodeURIComponent(id)}`;

export const adminApi = {
  // Session -----------------------------------------------------------------
  /** `{owner, demo_mode}`; `owner.role` is `"admin"` for platform admins. */
  me: () => request("GET", "/api/v1/auth/me"),
  logout: () => request("POST", "/api/v1/auth/logout"),
  /** `{providers, demo_mode, dev_auth_enabled}`: the configured sign-in providers. */
  providers: () => request("GET", "/api/v1/auth/providers"),
  /** `{demo_mode, accounts}` while the server runs with DEMO_MODE=true; 404 otherwise. */
  demoAccounts: () => request("GET", "/api/v1/auth/demo-accounts"),
  /**
   * DEMO_MODE only: sign in to a seeded `@demo.local` account by email, without a
   * password. `{owner, session_token}`; the server also sets the session cookie.
   */
  demoLogin: (email) => request("POST", "/api/v1/auth/demo-login", { body: { email } }),

  // Reads -------------------------------------------------------------------
  overview: () => request("GET", `${ADMIN}/overview`),
  /** `{owners, total, limit, offset}`. Filters: `q`, `role`, `limit`, `offset`. */
  owners: (query = {}) => request("GET", `${ADMIN}/owners`, { query }),
  ownerDetail: (id) => request("GET", owner(id)),
  /**
   * `{devices, total, limit, offset}`. Filters: `q`, `owner_id`, `status`,
   * `battery_tier`, `lost_only`, `limit`, `offset`.
   */
  devices: (query = {}) => request("GET", `${ADMIN}/devices`, { query }),
  deviceDetail: (id) => request("GET", device(id)),
  /**
   * The cells collars reported, grouped by `(rat, mcc, mnc, tac, cell_id)`:
   * `{summary, cells, total, limit, offset}`; `summary` covers every match,
   * not only this page. Filters: `q`, `rat`, `device_id`, `limit`, `offset`.
   */
  cells: (query = {}) => request("GET", `${ADMIN}/cells`, { query }),
  /** `{cell, devices, observations}`; `limit` bounds the observations. */
  cellDetail: ({ rat, mcc, mnc, tac, cell_id }, query = {}) =>
    request("GET", `${ADMIN}/cells/${encodeURIComponent(rat)}/${mcc}/${mnc}/${tac}/${cell_id}`, { query }),
  /** `{deliveries, total, limit, offset}`. Filters: `status`, `channel`, `limit`, `offset`. */
  deliveries: (query = {}) => request("GET", `${ADMIN}/deliveries`, { query }),
  /**
   * Lost and found reports, the most flagged first: `{reports, total, limit,
   * offset}`. Filters: `status`, `flagged_only`, `limit`, `offset`.
   */
  communityReports: (query = {}) => request("GET", `${ADMIN}/community-reports`, { query }),
  /** `{audit_logs, total, limit, offset}`, newest first. Filters: `action`, `limit`, `offset`. */
  auditLogs: (query = {}) => request("GET", `${ADMIN}/audit-logs`, { query }),

  // Support actions (each one is audited by the server) -----------------------
  /** `{owner}`. 409 when it would demote the last admin. */
  setOwnerRole: (id, role) => request("PATCH", `${owner(id)}/role`, { body: { role } }),
  /** `{owner_id, revoked_sessions}`. */
  revokeOwnerSessions: (id) => request("POST", `${owner(id)}/revoke-sessions`),
  /** `{device, changed}`; `changed` is false when the pet was not lost. */
  clearDeviceLost: (id) => request("DELETE", `${device(id)}/lost`),
  /** `{delivery}`. 409 unless the delivery is `dead_letter`. */
  retryDelivery: (id) => request("POST", `${delivery(id)}/retry`),
  /** `{report, changed}`; `changed` is false when it was already removed. */
  removeCommunityReport: (id) => request("POST", `${ADMIN}/community-reports/${encodeURIComponent(id)}/remove`),
};
