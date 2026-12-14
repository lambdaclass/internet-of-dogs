// pet-tracker live map.
//
// Plain browser JavaScript with no build step. Data comes from the REST API on
// (re)connect and is then kept up to date by the `/api/v1/ws` WebSocket.
//
// Security: strings from the API are only ever rendered with `textContent`
// (via the `h` helper) or handed to Leaflet as DOM nodes. Nothing from the
// API is ever assigned to `innerHTML` or passed to Leaflet as an HTML string.

const OSM_TILES = "https://tile.openstreetmap.org/{z}/{x}/{y}.png";
// Static, trusted markup required by the OpenStreetMap tile usage policy.
const OSM_ATTRIBUTION =
  '&copy; <a href="https://www.openstreetmap.org/copyright">OpenStreetMap</a> contributors';

const HISTORY_WINDOW_MS = 6 * 60 * 60 * 1000;
const HISTORY_LIMIT = 5000;
const ALERTS_PER_DEVICE = 50;
const MAX_ALERTS = 100;
const MAX_TRAIL_POINTS = 5000;
const FIX_ZOOM = 17;
const RECONNECT_MIN_MS = 500;
const RECONNECT_MAX_MS = 10_000;
const PING_INTERVAL_MS = 25_000;
const STALE_SOCKET_MS = 60_000;
const SNAPSHOT_RETRY_MS = 3_000;

// Device colors avoid green and red, which are reserved for zone status.
const DEVICE_COLORS = [
  "#2563eb",
  "#9333ea",
  "#db2777",
  "#ea580c",
  "#0891b2",
  "#4f46e5",
  "#ca8a04",
  "#0d9488",
];
const ZONE_COLORS = { inside: "#16a34a", outside: "#dc2626", unknown: "#64748b" };
const ALERT_LABELS = {
  exited_safe_zone: "Left safe zone",
  entered_safe_zone: "Back in safe zone",
};

// DOM ------------------------------------------------------------------------

const ui = {
  connection: document.getElementById("connection"),
  connectionLabel: document.getElementById("connection-label"),
  devices: document.getElementById("devices"),
  deviceCount: document.getElementById("device-count"),
  empty: document.getElementById("empty-state"),
  follow: document.getElementById("follow"),
  alerts: document.getElementById("alerts"),
  alertsEmpty: document.getElementById("alerts-empty"),
  toast: document.getElementById("toast"),
};

/**
 * Create an element. Children that are not nodes become text nodes, so API
 * strings are never parsed as HTML.
 */
function h(tag, props = {}, ...children) {
  const node = document.createElement(tag);
  for (const [key, value] of Object.entries(props)) {
    if (value === null || value === undefined || value === false) continue;
    if (key === "className") node.className = value;
    else if (key === "style") Object.assign(node.style, value);
    else if (key.startsWith("on")) node.addEventListener(key.slice(2), value);
    else node.setAttribute(key, value === true ? "" : String(value));
  }
  for (const child of children.flat()) {
    if (child === null || child === undefined || child === false) continue;
    node.append(child instanceof Node ? child : String(child));
  }
  return node;
}

// Formatting -------------------------------------------------------------------

const pad = (n) => String(n).padStart(2, "0");

function formatTime(iso) {
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) return String(iso);
  return (
    `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())} ` +
    `${pad(date.getHours())}:${pad(date.getMinutes())}:${pad(date.getSeconds())}`
  );
}

function formatAgo(iso) {
  const seconds = Math.round((Date.now() - Date.parse(iso)) / 1000);
  if (!Number.isFinite(seconds)) return "—";
  if (seconds < 5) return "just now";
  if (seconds < 60) return `${seconds} s ago`;
  const minutes = Math.round(seconds / 60);
  if (minutes < 60) return `${minutes} min ago`;
  const hours = Math.round(minutes / 60);
  if (hours < 48) return `${hours} h ago`;
  return formatTime(iso).slice(0, 10);
}

function formatDistance(meters) {
  if (typeof meters !== "number" || !Number.isFinite(meters)) return "—";
  if (meters < 1000) return `${Math.round(meters)} m`;
  return `${(meters / 1000).toFixed(meters < 10_000 ? 2 : 1)} km`;
}

function formatCoordinates(point) {
  return `${point.latitude.toFixed(6)}, ${point.longitude.toFixed(6)}`;
}

function formatBattery(point) {
  return point && typeof point.battery_pct === "number" ? `${point.battery_pct}%` : "—";
}

function formatSpeed(point) {
  if (!point || typeof point.speed_mps !== "number") return "—";
  return `${point.speed_mps.toFixed(1)} m/s (${(point.speed_mps * 3.6).toFixed(1)} km/h)`;
}

function formatAccuracy(point) {
  return point && typeof point.accuracy_m === "number" ? `±${point.accuracy_m.toFixed(1)} m` : "—";
}

/** Great-circle distance in meters, used until the server reports a status. */
function distanceMeters(lat1, lng1, lat2, lng2) {
  const toRad = Math.PI / 180;
  const dLat = (lat2 - lat1) * toRad;
  const dLng = (lng2 - lng1) * toRad;
  const a =
    Math.sin(dLat / 2) ** 2 +
    Math.cos(lat1 * toRad) * Math.cos(lat2 * toRad) * Math.sin(dLng / 2) ** 2;
  return 2 * 6_371_008.8 * Math.asin(Math.sqrt(a));
}

const timeOf = (iso) => Date.parse(iso);

// Map ----------------------------------------------------------------------------

const map = L.map("map", { worldCopyJump: true }).setView([20, 0], 2);
L.tileLayer(OSM_TILES, { maxZoom: 19, attribution: OSM_ATTRIBUTION }).addTo(map);

// Zones sit below trails and accuracy rings; fixes sit above everything else.
map.createPane("zones").style.zIndex = "350";
map.createPane("fixes").style.zIndex = "450";

// Application state ------------------------------------------------------------

const state = {
  /** device id -> DeviceView */
  views: new Map(),
  selectedId: null,
  follow: true,
  /** False until the map has been moved to real data once. */
  viewInitialized: false,
  /** False until the first REST snapshot has loaded. */
  snapshotLoaded: false,
  /** Newest first. */
  alerts: [],
  alertIds: new Set(),
  freshAlertIds: new Set(),
  nextColor: 0,
  /** While a REST snapshot loads, WebSocket events are buffered here. */
  loading: false,
  buffered: [],
  snapshotGeneration: 0,
};

// Device views -------------------------------------------------------------------

function createView(device) {
  const color = DEVICE_COLORS[state.nextColor++ % DEVICE_COLORS.length];
  const view = {
    device,
    color,
    /** zone id -> { zone, circle } */
    zones: new Map(),
    /** zone id -> { inside, distance_m } for the latest fix */
    zoneStatus: new Map(),
    latest: null,
    /** Trail points sorted by time: { time, latlng } */
    points: [],
    seen: new Set(),
    trail: L.polyline([], { color, weight: 3, opacity: 0.75, interactive: false }).addTo(map),
    accuracy: null,
    marker: null,
    card: null,
  };
  view.card = createCard(view);
  return view;
}

function createCard(view) {
  const select = () => selectDevice(view.device.id, { focus: true });
  const refs = {
    name: h("div", { className: "device__name" }, view.device.name),
    badge: h("span", { className: "badge" }),
    hardware: h("div", { className: "device__hardware" }, view.device.hardware_id),
    battery: h("dd"),
    distance: h("dd"),
    lastFix: h("dd"),
  };
  const metric = (label, value) => h("div", { className: "metric" }, h("dt", {}, label), value);
  const root = h(
    "article",
    {
      className: "device",
      tabindex: "0",
      role: "button",
      "aria-label": `Show ${view.device.name} on the map`,
      onclick: select,
      onkeydown: (event) => {
        if (event.key === "Enter" || event.key === " ") {
          event.preventDefault();
          select();
        }
      },
    },
    h("span", { className: "device__color", style: { background: view.color } }),
    refs.name,
    refs.badge,
    refs.hardware,
    h(
      "dl",
      { className: "device__metrics" },
      metric("Battery", refs.battery),
      metric("Safe zone", refs.distance),
      metric("Last fix", refs.lastFix),
    ),
  );
  refs.batteryMetric = refs.battery.parentElement;
  return { root, refs };
}

function deviceStatus(view) {
  if (!view.latest) return { key: "nofix", label: "No fix" };
  const statuses = [...view.zoneStatus.values()];
  if (statuses.length === 0) return { key: "nozone", label: "No zones" };
  return statuses.some((status) => status.inside)
    ? { key: "inside", label: "Inside" }
    : { key: "outside", label: "Outside" };
}

/** The zone whose center is closest to the latest fix. */
function nearestZone(view) {
  let nearest = null;
  for (const [zoneId, status] of view.zoneStatus) {
    const entry = view.zones.get(zoneId);
    if (!entry) continue;
    if (!nearest || status.distance_m < nearest.status.distance_m) {
      nearest = { zone: entry.zone, status };
    }
  }
  return nearest;
}

function renderCard(view) {
  const { root, refs } = view.card;
  const status = deviceStatus(view);
  refs.badge.textContent = status.label;
  refs.badge.className = `badge badge--${status.key}`;

  refs.battery.textContent = formatBattery(view.latest);
  const battery = view.latest?.battery_pct;
  refs.batteryMetric.classList.toggle("metric--low", typeof battery === "number" && battery < 20);

  const nearest = nearestZone(view);
  if (nearest) {
    refs.distance.textContent = `${formatDistance(nearest.status.distance_m)} · ${nearest.zone.name}`;
    refs.distance.title = `${formatDistance(nearest.status.distance_m)} from the center of ${nearest.zone.name} (radius ${formatDistance(nearest.zone.radius_m)})`;
  } else {
    refs.distance.textContent = "—";
    refs.distance.removeAttribute("title");
  }

  renderLastFix(view);
  root.classList.toggle("device--selected", view.device.id === state.selectedId);
}

function renderLastFix(view) {
  const { lastFix } = view.card.refs;
  if (view.latest) {
    lastFix.textContent = formatAgo(view.latest.recorded_at);
    lastFix.title = formatTime(view.latest.recorded_at);
  } else {
    lastFix.textContent = "—";
    lastFix.removeAttribute("title");
  }
}

function buildPopup(view) {
  const point = view.latest;
  const rows = [
    ["Hardware ID", view.device.hardware_id],
    ["Coordinates", point ? formatCoordinates(point) : "—"],
    ["Battery", formatBattery(point)],
    ["Accuracy", formatAccuracy(point)],
    ["Speed", formatSpeed(point)],
    ["Recorded", point ? formatTime(point.recorded_at) : "—"],
  ];
  return h(
    "div",
    { className: "popup" },
    h("div", { className: "popup__title" }, view.device.name),
    h(
      "dl",
      {},
      rows.flatMap(([label, value]) => [h("dt", {}, label), h("dd", {}, value)]),
    ),
  );
}

function zoneTooltip(view, zoneId) {
  const entry = view.zones.get(zoneId);
  if (!entry) return h("span");
  const status = view.zoneStatus.get(zoneId);
  const detail = status
    ? `${status.inside ? "Inside" : "Outside"} · ${formatDistance(status.distance_m)} from center`
    : "No fix yet";
  return h(
    "div",
    { className: "zone-tooltip" },
    h("strong", {}, entry.zone.name),
    h("span", {}, `Radius ${formatDistance(entry.zone.radius_m)} · ${view.device.name}`),
    h("br"),
    h("span", {}, detail),
  );
}

function styleZone(view, zoneId) {
  const entry = view.zones.get(zoneId);
  if (!entry) return;
  const status = view.zoneStatus.get(zoneId);
  const color = status ? (status.inside ? ZONE_COLORS.inside : ZONE_COLORS.outside) : ZONE_COLORS.unknown;
  entry.circle.setStyle({ color, fillColor: color });
}

function addZone(view, zone) {
  if (view.zones.has(zone.id)) return false;
  const circle = L.circle([zone.center_lat, zone.center_lng], {
    radius: zone.radius_m,
    pane: "zones",
    weight: 2,
    opacity: 0.9,
    fillOpacity: 0.12,
    dashArray: zone.active ? null : "6 6",
  });
  circle.bindTooltip(() => zoneTooltip(view, zone.id), { sticky: true });
  circle.on("click", () => selectDevice(view.device.id, { focus: false }));
  circle.addTo(map);
  view.zones.set(zone.id, { zone, circle });
  if (view.latest && zone.active) view.zoneStatus.set(zone.id, localZoneStatus(view.latest, zone));
  styleZone(view, zone.id);
  return true;
}

function removeZone(view, zoneId) {
  const entry = view.zones.get(zoneId);
  if (!entry) return;
  entry.circle.remove();
  view.zones.delete(zoneId);
  view.zoneStatus.delete(zoneId);
}

/** Client-side inside/outside estimate, replaced by the server's on the next fix. */
function localZoneStatus(point, zone) {
  const distance_m = distanceMeters(point.latitude, point.longitude, zone.center_lat, zone.center_lng);
  return { inside: distance_m <= zone.radius_m, distance_m };
}

function recomputeLocalStatuses(view) {
  view.zoneStatus = new Map();
  if (!view.latest) return;
  for (const { zone } of view.zones.values()) {
    if (zone.active) view.zoneStatus.set(zone.id, localZoneStatus(view.latest, zone));
  }
}

/** Add a fix to the trail. Returns false if it was already there. */
function addTrailPoint(view, point) {
  const time = timeOf(point.recorded_at);
  if (!Number.isFinite(time) || view.seen.has(time)) return false;
  view.seen.add(time);
  const entry = { time, latlng: L.latLng(point.latitude, point.longitude) };
  const last = view.points[view.points.length - 1];
  if (!last || time >= last.time) {
    view.points.push(entry);
    view.trail.addLatLng(entry.latlng);
  } else {
    // Late, out-of-order delivery: keep the trail chronological.
    const index = view.points.findIndex((existing) => existing.time > time);
    view.points.splice(index, 0, entry);
    view.trail.setLatLngs(view.points.map((p) => p.latlng));
  }
  if (view.points.length > MAX_TRAIL_POINTS) {
    view.points.splice(0, view.points.length - MAX_TRAIL_POINTS);
    view.trail.setLatLngs(view.points.map((p) => p.latlng));
  }
  return true;
}

function isNewerThanLatest(view, point) {
  return !view.latest || timeOf(point.recorded_at) >= timeOf(view.latest.recorded_at);
}

/** Move the marker and accuracy ring to `point` and refresh everything shown for it. */
function setLatest(view, point) {
  view.latest = point;
  const latlng = [point.latitude, point.longitude];

  if (!view.marker) {
    view.marker = L.circleMarker(latlng, {
      pane: "fixes",
      radius: view.device.id === state.selectedId ? 11 : 8,
      color: "#ffffff",
      weight: 3,
      fillColor: view.color,
      fillOpacity: 1,
    });
    view.marker.bindPopup(() => buildPopup(view));
    view.marker.bindTooltip(() => h("span", {}, view.device.name), { direction: "top", offset: [0, -10] });
    view.marker.on("click", () => selectDevice(view.device.id, { focus: false }));
    view.marker.addTo(map);
  } else {
    view.marker.setLatLng(latlng);
  }
  if (view.marker.isPopupOpen()) view.marker.getPopup().update();

  if (typeof point.accuracy_m === "number" && point.accuracy_m > 0) {
    if (!view.accuracy) {
      view.accuracy = L.circle(latlng, {
        radius: point.accuracy_m,
        color: view.color,
        weight: 1,
        opacity: 0.5,
        fillColor: view.color,
        fillOpacity: 0.1,
        interactive: false,
      }).addTo(map);
    } else {
      view.accuracy.setLatLng(latlng).setRadius(point.accuracy_m);
    }
  } else if (view.accuracy) {
    view.accuracy.remove();
    view.accuracy = null;
  }

  for (const zoneId of view.zones.keys()) styleZone(view, zoneId);
  renderCard(view);
}

function addView(view, { prepend }) {
  state.views.set(view.device.id, view);
  if (prepend) ui.devices.prepend(view.card.root);
  else ui.devices.append(view.card.root);
  styleSelection(view);
}

function removeView(view) {
  view.trail.remove();
  view.marker?.remove();
  view.accuracy?.remove();
  for (const { circle } of view.zones.values()) circle.remove();
  view.card.root.remove();
  state.views.delete(view.device.id);
}

function renderDeviceList() {
  const count = state.views.size;
  ui.deviceCount.textContent = count > 0 ? String(count) : "";
  ui.empty.hidden = count > 0 || !state.snapshotLoaded;
}

// Selection and camera -----------------------------------------------------------

function selectDevice(id, { focus }) {
  if (!state.views.has(id)) return;
  state.selectedId = id;
  setFollow(true);
  for (const view of state.views.values()) styleSelection(view);
  if (focus) focusView(state.views.get(id));
}

/** Emphasise the selected device's card, trail and marker. */
function styleSelection(view) {
  const selected = view.device.id === state.selectedId;
  view.card.root.classList.toggle("device--selected", selected);
  view.trail.setStyle({ opacity: selected ? 0.9 : 0.4, weight: selected ? 4 : 3 });
  view.marker?.setRadius(selected ? 11 : 8);
  if (selected) view.marker?.bringToFront();
}

/** Pick a device when none is selected (or the selected one is gone). */
function ensureSelection() {
  if (state.selectedId && state.views.has(state.selectedId)) {
    for (const view of state.views.values()) styleSelection(view);
    return;
  }
  state.selectedId = null;
  const views = [...state.views.values()];
  const choice = views.find((view) => view.latest) ?? views[0];
  if (choice) selectDevice(choice.device.id, { focus: false });
}

function focusView(view) {
  if (!view) return false;
  if (view.latest) {
    map.setView([view.latest.latitude, view.latest.longitude], Math.max(map.getZoom(), state.viewInitialized ? 15 : FIX_ZOOM));
  } else if (view.zones.size > 0) {
    const bounds = L.latLngBounds([]);
    for (const { circle } of view.zones.values()) bounds.extend(circle.getBounds());
    map.fitBounds(bounds, { padding: [40, 40], maxZoom: FIX_ZOOM });
  } else {
    return false;
  }
  state.viewInitialized = true;
  return true;
}

function setFollow(enabled) {
  state.follow = enabled;
  ui.follow.checked = enabled;
}

ui.follow.addEventListener("change", () => {
  state.follow = ui.follow.checked;
  const view = state.views.get(state.selectedId);
  if (state.follow && view?.latest) map.panTo([view.latest.latitude, view.latest.longitude]);
});

// Dragging the map means the user wants to look elsewhere.
map.on("dragstart", () => setFollow(false));

// Alerts ---------------------------------------------------------------------------

function insertAlert(alert, { fresh }) {
  if (state.alertIds.has(alert.id)) return;
  state.alertIds.add(alert.id);
  if (fresh) state.freshAlertIds.add(alert.id);
  state.alerts.push(alert);
}

function renderAlerts() {
  state.alerts.sort(
    (a, b) => timeOf(b.recorded_at) - timeOf(a.recorded_at) || timeOf(b.created_at) - timeOf(a.created_at),
  );
  if (state.alerts.length > MAX_ALERTS) {
    for (const dropped of state.alerts.splice(MAX_ALERTS)) {
      state.alertIds.delete(dropped.id);
      state.freshAlertIds.delete(dropped.id);
    }
  }
  ui.alerts.replaceChildren(...state.alerts.map(alertItem));
  ui.alertsEmpty.hidden = state.alerts.length > 0;
  state.freshAlertIds.clear();
}

function alertItem(alert) {
  const known = Object.hasOwn(ALERT_LABELS, alert.alert_type);
  const classes = ["alert"];
  if (known) classes.push(`alert--${alert.alert_type}`);
  if (state.freshAlertIds.has(alert.id)) classes.push("alert--fresh");
  const device = state.views.get(alert.device_id)?.device;
  return h(
    "li",
    { className: classes.join(" ") },
    h("div", { className: "alert__title" }, known ? ALERT_LABELS[alert.alert_type] : String(alert.alert_type)),
    h("div", { className: "alert__message" }, alert.message),
    h(
      "div",
      { className: "alert__meta" },
      `${formatTime(alert.recorded_at)}${device ? ` · ${device.hardware_id}` : ""}`,
    ),
  );
}

function removeAlertsFor(deviceId) {
  state.alerts = state.alerts.filter((alert) => {
    if (alert.device_id !== deviceId) return true;
    state.alertIds.delete(alert.id);
    return false;
  });
}

// REST snapshot -------------------------------------------------------------------

class HttpError extends Error {
  constructor(path, status) {
    super(`${path} returned HTTP ${status}`);
    this.status = status;
  }
}

async function getJson(path) {
  const response = await fetch(path, { headers: { Accept: "application/json" } });
  if (!response.ok) throw new HttpError(path, response.status);
  return response.json();
}

async function loadDeviceDetails(device) {
  const base = `/api/v1/devices/${encodeURIComponent(device.id)}`;
  try {
    const [zones, latest, alerts] = await Promise.all([
      getJson(`${base}/safe-zones`),
      getJson(`${base}/latest`).catch((error) => (error.status === 404 ? null : Promise.reject(error))),
      getJson(`${base}/alerts?${new URLSearchParams({ limit: ALERTS_PER_DEVICE })}`),
    ]);
    let points = [];
    if (latest) {
      // History is returned oldest first, so ask for a window that ends at
      // the latest fix to get the most recent part of the route.
      const from = new Date(timeOf(latest.telemetry.recorded_at) - HISTORY_WINDOW_MS).toISOString();
      const query = new URLSearchParams({ from, limit: HISTORY_LIMIT });
      points = (await getJson(`${base}/history?${query}`)).points;
    }
    return {
      device,
      zones: zones.safe_zones,
      latest: latest ? latest.telemetry : null,
      points,
      alerts: alerts.alerts,
    };
  } catch (error) {
    // The device was deleted while loading; its device_deleted event follows.
    if (error.status === 404) return null;
    throw error;
  }
}

/**
 * Load the full state over REST. Called after every `connected` frame, so
 * nothing published while the socket was down is missed. Events that arrive
 * while loading are buffered and replayed afterwards; every handler is
 * idempotent, so events already reflected in the snapshot are harmless.
 */
async function loadSnapshot() {
  const generation = ++state.snapshotGeneration;
  state.loading = true;
  state.buffered = [];
  try {
    const { devices } = await getJson("/api/v1/devices");
    const loaded = await Promise.all(devices.map(loadDeviceDetails));
    if (generation !== state.snapshotGeneration) return;

    for (const view of [...state.views.values()]) removeView(view);
    state.alerts = [];
    state.alertIds.clear();
    state.nextColor = 0;

    // The API lists devices newest first.
    for (const entry of loaded) {
      if (!entry) continue;
      const view = createView(entry.device);
      addView(view, { prepend: false });
      for (const zone of entry.zones) addZone(view, zone);
      for (const point of entry.points) addTrailPoint(view, point);
      if (entry.latest) {
        addTrailPoint(view, entry.latest);
        view.latest = entry.latest;
        recomputeLocalStatuses(view);
        setLatest(view, entry.latest);
      }
      for (const alert of entry.alerts) insertAlert(alert, { fresh: false });
      renderCard(view);
    }

    const buffered = state.buffered;
    state.buffered = [];
    state.loading = false;
    for (const message of buffered) applyEvent(message);

    state.snapshotLoaded = true;
    renderDeviceList();
    renderAlerts();
    ensureSelection();
    if (!state.viewInitialized) focusView(state.views.get(state.selectedId));
  } catch (error) {
    if (generation !== state.snapshotGeneration) return;
    showToast(`Could not load devices (${error.message}). Retrying...`);
    setTimeout(() => {
      if (generation === state.snapshotGeneration && socket.current?.readyState === WebSocket.OPEN) {
        loadSnapshot();
      }
    }, SNAPSHOT_RETRY_MS);
  }
}

// Live events -----------------------------------------------------------------------

function applyEvent(message) {
  switch (message.type) {
    case "device_created":
      return onDeviceCreated(message.device);
    case "device_deleted":
      return onDeviceDeleted(message.device_id);
    case "safe_zone_created":
      return onSafeZoneCreated(message.safe_zone);
    case "safe_zone_deleted":
      return onSafeZoneDeleted(message.device_id, message.safe_zone_id);
    case "telemetry":
      return onTelemetry(message);
    default:
      return undefined;
  }
}

function onDeviceCreated(device) {
  if (state.views.has(device.id)) return;
  const view = createView(device);
  addView(view, { prepend: true });
  renderCard(view);
  renderDeviceList();
  ensureSelection();
}

function onDeviceDeleted(deviceId) {
  const view = state.views.get(deviceId);
  if (!view) return;
  removeView(view);
  removeAlertsFor(deviceId);
  renderDeviceList();
  renderAlerts();
  ensureSelection();
}

function onSafeZoneCreated(zone) {
  const view = state.views.get(zone.device_id);
  if (!view || !addZone(view, zone)) return;
  renderCard(view);
  // Opened before the simulator ran: show the new zone straight away.
  if (!state.viewInitialized) {
    map.fitBounds(view.zones.get(zone.id).circle.getBounds(), { padding: [40, 40], maxZoom: FIX_ZOOM });
    state.viewInitialized = true;
  }
}

function onSafeZoneDeleted(deviceId, zoneId) {
  const view = state.views.get(deviceId);
  if (!view) return;
  removeZone(view, zoneId);
  renderCard(view);
}

let resyncTimer = null;

function onTelemetry(message) {
  const point = message.telemetry;
  const view = state.views.get(point.device_id);
  if (!view) {
    // We missed this device's creation somehow; reload rather than guess.
    clearTimeout(resyncTimer);
    resyncTimer = setTimeout(loadSnapshot, 250);
    return;
  }
  if (!addTrailPoint(view, point)) return;

  if (isNewerThanLatest(view, point)) {
    // The server's verdict is authoritative for the zones it evaluated.
    view.zoneStatus = new Map(
      message.geofence_status
        .filter((status) => view.zones.has(status.safe_zone_id))
        .map((status) => [status.safe_zone_id, { inside: status.inside, distance_m: status.distance_m }]),
    );
    setLatest(view, point);
    const latlng = [point.latitude, point.longitude];
    if (!state.viewInitialized) {
      map.setView(latlng, FIX_ZOOM);
      state.viewInitialized = true;
    } else if (state.follow && state.selectedId === view.device.id) {
      map.panTo(latlng, { animate: true, duration: 0.5 });
    }
  }

  if (message.alerts_triggered.length > 0) {
    for (const alert of message.alerts_triggered) insertAlert(alert, { fresh: true });
    renderAlerts();
  }
}

// WebSocket ------------------------------------------------------------------------

const socket = {
  current: null,
  delay: RECONNECT_MIN_MS,
  timer: null,
  lastMessageAt: 0,
  everConnected: false,
};

function setConnection(key, label, title = "") {
  ui.connection.dataset.state = key;
  ui.connectionLabel.textContent = label;
  ui.connection.title = title;
}

function connect() {
  clearTimeout(socket.timer);
  if (socket.current) return;
  if (!navigator.onLine) {
    setConnection("disconnected", "Disconnected", "The browser is offline");
    return;
  }
  const scheme = location.protocol === "https:" ? "wss:" : "ws:";
  const ws = new WebSocket(`${scheme}//${location.host}/api/v1/ws`);
  socket.current = ws;
  if (socket.everConnected) setConnection("reconnecting", "Reconnecting...");

  ws.addEventListener("open", () => {
    socket.delay = RECONNECT_MIN_MS;
    socket.lastMessageAt = Date.now();
    socket.everConnected = true;
    setConnection("connected", "Connected");
  });
  ws.addEventListener("message", (event) => {
    socket.lastMessageAt = Date.now();
    handleFrame(event.data);
  });
  ws.addEventListener("close", () => {
    if (socket.current !== ws) return;
    socket.current = null;
    scheduleReconnect();
  });
}

function scheduleReconnect() {
  clearTimeout(socket.timer);
  if (!navigator.onLine) {
    setConnection("disconnected", "Disconnected", "The browser is offline");
    return;
  }
  // Exponential backoff with a little jitter, capped at RECONNECT_MAX_MS.
  const delay = Math.min(socket.delay, RECONNECT_MAX_MS);
  socket.delay = Math.min(socket.delay * 2, RECONNECT_MAX_MS);
  const wait = Math.round(delay * (0.8 + Math.random() * 0.4));
  setConnection("reconnecting", "Reconnecting...", `Next attempt in ${(wait / 1000).toFixed(1)} s`);
  socket.timer = setTimeout(connect, wait);
}

function dropSocket() {
  const ws = socket.current;
  if (!ws) return;
  socket.current = null;
  ws.close();
}

function handleFrame(data) {
  let message;
  try {
    message = JSON.parse(data);
  } catch {
    return;
  }
  if (!message || typeof message.type !== "string") return;
  if (message.type === "connected") {
    loadSnapshot();
  } else if (message.type === "pong") {
    // Heartbeat reply; `lastMessageAt` is already updated.
  } else if (state.loading) {
    state.buffered.push(message);
  } else {
    applyEvent(message);
  }
}

// Application-level heartbeat: detects half-open connections that the browser
// would otherwise only notice after a long TCP timeout.
setInterval(() => {
  const ws = socket.current;
  if (!ws || ws.readyState !== WebSocket.OPEN) return;
  if (Date.now() - socket.lastMessageAt > STALE_SOCKET_MS) {
    dropSocket();
    scheduleReconnect();
  } else {
    ws.send("ping");
  }
}, PING_INTERVAL_MS);

window.addEventListener("offline", () => {
  dropSocket();
  clearTimeout(socket.timer);
  setConnection("disconnected", "Disconnected", "The browser is offline");
});
window.addEventListener("online", () => {
  socket.delay = RECONNECT_MIN_MS;
  connect();
});

// Misc ------------------------------------------------------------------------------

let toastTimer = null;

function showToast(text) {
  ui.toast.textContent = text;
  ui.toast.hidden = false;
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => {
    ui.toast.hidden = true;
  }, 5000);
}

// Keep "x s ago" labels fresh.
setInterval(() => {
  for (const view of state.views.values()) renderLastFix(view);
}, 5000);

renderDeviceList();
renderAlerts();
connect();
