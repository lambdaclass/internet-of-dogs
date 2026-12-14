// REST client for the pet-tracker API (`/api/v1`).
//
// Every call resolves with the parsed JSON body (or null for 204 No Content)
// and rejects with an ApiError carrying the HTTP status and the server's
// `{"error": "..."}` message when there is one.

export class ApiError extends Error {
  constructor(status, message, path) {
    super(message);
    this.name = "ApiError";
    this.status = status;
    this.path = path;
  }
}

async function request(method, path, body) {
  const init = { method, headers: { Accept: "application/json" } };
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
    throw new ApiError(response.status, message, path);
  }
  return data;
}

const device = (id) => `/api/v1/devices/${encodeURIComponent(id)}`;
const zone = (id, zoneId) => `${device(id)}/safe-zones/${encodeURIComponent(zoneId)}`;

export const api = {
  // Devices
  listDevices: () => request("GET", "/api/v1/devices"),
  createDevice: (name, hardwareId) =>
    request("POST", "/api/v1/devices", { name, hardware_id: hardwareId }),
  deleteDevice: (id) => request("DELETE", device(id)),
  rotateToken: (id) => request("POST", `${device(id)}/rotate-token`),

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
};
