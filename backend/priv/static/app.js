// internet-of-dogs web app: sign-in, live map, device and safe zone management,
// tracking mode and sharing controls, the community pet map, history playback
// and alerts.
//
// Plain browser ES modules with no build step, served by the backend at `/`
// and `/static/*`. The page starts with `GET /api/v1/auth/me`: without a
// session it shows the sign-in screen and opens no WebSocket. Once signed in,
// data comes from the REST API on every (re)connect and is then kept up to
// date by the `/api/v1/ws` WebSocket.
//
// Security: strings from the API are only ever rendered with `textContent`
// (via the `h` helper) or handed to Leaflet as DOM nodes. Nothing from the
// API is ever parsed as markup or passed to Leaflet as an HTML string.

import { api, onUnauthorized } from "./api.js";
import { consumeAuthError, createAuth, isDemoEmail } from "./auth.js";
import { createCommunity, ownerHandle } from "./community.js";
import { copyText, h, hydrateIcons, icon, randomHex } from "./dom.js";
import * as fmt from "./format.js";
import { createHistory } from "./history.js";
import { notifications } from "./notify.js";
import * as poly from "./polygon.js";
import { createZoneEditor } from "./zone-editor.js";

const OSM_TILES = "https://tile.openstreetmap.org/{z}/{x}/{y}.png";
// Static, trusted markup required by the OpenStreetMap tile usage policy.
const OSM_ATTRIBUTION =
  '&copy; <a href="https://www.openstreetmap.org/copyright">OpenStreetMap</a> contributors';

const APP_TITLE = "Internet of Dogs · Live map";
const LIVE_TRAIL_WINDOW_MS = 6 * 60 * 60 * 1000;
const LIVE_TRAIL_LIMIT = 5000;
const ALERTS_PER_DEVICE = 50;
const MAX_ALERTS = 100;
const MAX_TRAIL_POINTS = 5000;
const FIX_ZOOM = 17;
const ALERT_ZOOM = 16;
const BATTERY_LOW_PCT = 20;
const RECONNECT_MIN_MS = 500;
const RECONNECT_MAX_MS = 10_000;
const PING_INTERVAL_MS = 25_000;
const STALE_SOCKET_MS = 60_000;
const SNAPSHOT_RETRY_MS = 3_000;
const ACK_CONCURRENCY = 6;
const DEFAULT_SIMULATOR_ORIGIN = "http://localhost:8080";
const SESSION_RETRY_MS = 3_000;
const COMMUNITY_LIMIT = 200;
/** Community pets this close to your own pets are included in the first view. */
const NEARBY_COMMUNITY_M = 5_000;
const OVERVIEW_ZOOM = 15;

// Device colors avoid green and red, which are reserved for zone status.
const DEVICE_COLORS = ["#2563eb", "#9333ea", "#db2777", "#ea580c", "#0891b2", "#4f46e5", "#ca8a04", "#0d9488"];
const ZONE_COLORS = { inside: "#16a34a", outside: "#dc2626", unknown: "#64748b", paused: "#94a3b8" };
/** Halo around your own pets while they are reported lost. */
const LOST_COLOR = "#dc2626";

const ALERT_KINDS = {
  exited_safe_zone: { label: "Left safe zone", tone: "danger", icon: "shieldX", color: "#dc2626" },
  entered_safe_zone: { label: "Back in safe zone", tone: "success", icon: "shieldCheck", color: "#16a34a" },
  low_battery: { label: "Low battery", tone: "warning", icon: "batteryLow", color: "#d97706" },
  critical_battery: { label: "Critical battery", tone: "danger", icon: "batteryAlert", color: "#dc2626" },
};
/** Fresh alerts of these types trigger a desktop notification and chime. */
const NOTIFY_ALERT_TYPES = new Set(["exited_safe_zone", "critical_battery"]);

const TRACKING_MODES = {
  eco: { label: "Eco", intervalKey: "eco_interval_s" },
  normal: { label: "Normal", intervalKey: "normal_interval_s" },
  // Live is private high-frequency tracking: it never reports the pet lost
  // and never changes what other users see (that is the Lost pet control).
  live: { label: "Live", intervalKey: "live_interval_s" },
};
const INTERVAL_FIELDS = [
  { key: "live_interval_s", label: "Live", min: 15, max: 300 },
  { key: "normal_interval_s", label: "Normal", min: 60, max: 3600 },
  { key: "eco_interval_s", label: "Eco", min: 300, max: 7200 },
];
const ZONE_NAME_SUGGESTIONS = ["Home Yard", "Park", "Daycare", "Grandma's House", "Beach"];
const SHARING_LABELS = {
  community: "Community",
  lost_only: "Lost only",
  private: "Private",
};

// DOM ------------------------------------------------------------------------------

const $ = (id) => document.getElementById(id);

const ui = {
  app: $("app"),
  sidebarBody: $("sidebar-body"),
  sidebarHeader: $("sidebar-header"),
  sheetHandle: $("sheet-handle"),
  sheetToggle: $("sheet-toggle"),
  sheetToggleLabel: $("sheet-toggle-label"),
  sheetBadge: $("sheet-badge"),
  connection: $("connection"),
  connectionLabel: $("connection-label"),
  notifyToggle: $("notify-toggle"),
  accountBar: $("account-bar"),
  handleDetails: $("handle-details"),
  handleCurrent: $("handle-current"),
  handleForm: $("handle-form"),
  handleInput: $("handle-input"),
  handleSave: $("handle-save"),
  handleError: $("handle-error"),

  devices: $("devices"),
  deviceCount: $("device-count"),
  empty: $("empty-state"),
  follow: $("follow"),
  addDevice: $("add-device"),

  inspector: $("inspector"),
  inspectorColor: $("inspector-color"),
  inspectorName: $("inspector-title"),
  inspectorHardware: $("inspector-hardware"),
  inspectorMeta: $("inspector-meta"),
  liveBanner: $("live-banner"),
  liveBannerText: $("live-banner-text"),
  lostControl: $("lost-control"),
  lostTitle: $("lost-title"),
  lostDetail: $("lost-detail"),
  lostReport: $("lost-report"),
  lostFound: $("lost-found"),
  modeControl: $("mode-control"),
  modeButtons: [...document.querySelectorAll("#mode-control [data-mode]")],
  modeStatus: $("mode-status"),
  sharingControl: $("sharing-control"),
  sharingButtons: [...document.querySelectorAll("#sharing-control [data-visibility]")],
  approximateToggle: $("approximate-toggle"),
  sharingHelp: $("sharing-help"),
  intervalsForm: $("intervals-form"),
  intervalInputs: {
    live_interval_s: $("interval-live"),
    normal_interval_s: $("interval-normal"),
    eco_interval_s: $("interval-eco"),
  },
  intervalsError: $("intervals-error"),
  intervalsSave: $("intervals-save"),
  intervalsReset: $("intervals-reset"),
  addZone: $("add-zone"),
  zoneCount: $("zone-count"),
  zoneList: $("zone-list"),
  zonesEmpty: $("zones-empty"),
  rotateToken: $("rotate-token"),
  deleteDevice: $("delete-device"),

  alerts: $("alerts"),
  alertsEmpty: $("alerts-empty"),
  alertsUnread: $("alerts-unread"),
  ackAll: $("ack-all"),

  mapArea: $("map-area"),
  viewLive: $("view-live"),
  viewHistory: $("view-history"),
  liveChip: $("live-chip"),
  liveChipLabel: $("live-chip-label"),
  liveChipName: $("live-chip-name"),
  toast: $("toast"),

  deviceDialog: $("device-dialog"),
  deviceForm: $("device-form"),
  deviceName: $("device-name"),
  deviceHardware: $("device-hardware"),
  generateHardware: $("generate-hardware"),
  deviceFormError: $("device-form-error"),
  deviceSubmit: $("device-submit"),

  tokenDialog: $("token-dialog"),
  tokenTitle: $("token-dialog-title"),
  tokenLead: $("token-lead"),
  tokenValue: $("token-value"),
  tokenCopy: $("token-copy"),
  tokenCommand: $("token-command"),
  tokenCommandCopy: $("token-command-copy"),
  tokenCommandNote: $("token-command-note"),

  confirmDialog: $("confirm-dialog"),
  confirmTitle: $("confirm-title"),
  confirmMessage: $("confirm-message"),
  confirmOk: $("confirm-ok"),
  confirmCancel: $("confirm-cancel"),
};

hydrateIcons();

const mobileQuery = window.matchMedia("(max-width: 860px)");
const isCompact = () => mobileQuery.matches;

// Map --------------------------------------------------------------------------------

const map = L.map("map", { worldCopyJump: true }).setView([20, 0], 2);
L.tileLayer(OSM_TILES, { maxZoom: 19, attribution: OSM_ATTRIBUTION }).addTo(map);

// Community ~150 m areas sit below the safe zones, community pins below the
// owner's own fixes, and lost community pets above them. History, the zone
// editor preview, live fixes and the playback marker stack above the zones in
// that order.
for (const [name, zIndex] of [
  ["community-halos", 340],
  ["zones", 350],
  ["history", 420],
  ["editor", 430],
  ["community-pins", 440],
  ["fixes", 450],
  ["community-lost", 455],
  ["playback", 460],
]) {
  map.createPane(name).style.zIndex = String(zIndex);
}

/** Live trails, markers and accuracy rings; hidden while exploring history. */
const liveLayer = L.layerGroup().addTo(map);
/** Other owners' pets (managed by community.js); hidden while exploring history. */
const communityLayer = L.layerGroup().addTo(map);

// Application state ------------------------------------------------------------------

const state = {
  /** The signed-in owner ({ id, email, display_name, community_handle, created_at }), or null. */
  owner: null,
  /** Reported by `GET /api/v1/auth/me`: enables the demo user switcher. */
  demoMode: false,
  /** Bumped on every sign-in and sign-out; stale async results compare it. */
  sessionGeneration: 0,
  /** A sign-out or demo user switch is running. */
  switching: false,
  /** device id -> DeviceView */
  views: new Map(),
  selectedId: null,
  follow: true,
  /** "live" | "history" */
  mode: "live",
  /** False until the map has been moved to real data once. */
  viewInitialized: false,
  /** False until the first REST snapshot has loaded. */
  snapshotLoaded: false,
  /** Newest first. */
  alerts: [],
  alertIds: new Set(),
  freshAlertIds: new Set(),
  ackPending: new Set(),
  nextColor: 0,
  /** While a REST snapshot loads, WebSocket events are buffered here. */
  loading: false,
  buffered: [],
  snapshotGeneration: 0,
  /** Tracking mode change in flight: { deviceId, mode } */
  pendingMode: null,
  /** Sharing change in flight: { deviceId, patch } */
  pendingSharing: null,
  /** Lost report change in flight: { deviceId, action: "report" | "found" } */
  pendingLost: null,
  /** A community handle save is in flight. */
  handleSaving: false,
  intervalsDirty: false,
  intervalsSaving: false,
  intervalsServerError: null,
  /** Zones with a pause/resume/delete request in flight. */
  zoneBusy: new Set(),
  /** Keyed rows of the selected device's zone list: zone id -> row. */
  zoneRows: new Map(),
  zoneRowsDeviceId: null,
};

const selectedView = () => state.views.get(state.selectedId) ?? null;
const trackingMode = (view) => view?.device.config?.tracking_mode ?? null;
/** Live cadence: private high-frequency tracking. It is never shared and never means lost. */
const isLiveCadence = (view) => trackingMode(view) === "live";

/**
 * Reported lost and the report has not expired. An expired report still has
 * `is_lost: true`, but the server no longer shows the pet as lost.
 */
function isActivelyLost(device) {
  if (device?.is_lost !== true) return false;
  return !device.lost_expires_at || Date.parse(device.lost_expires_at) > Date.now();
}

/** "idle" (not reported lost) | "active" | "expired" */
function lostState(device) {
  if (device?.is_lost !== true) return "idle";
  return isActivelyLost(device) ? "active" : "expired";
}

const isLostView = (view) => isActivelyLost(view?.device);
const zoneActive = (zone) => zone.active !== false;
/** Polygon zones carry a closed ring of `{ lat, lng }` vertices instead of a center and radius. */
const isPolygonZone = (zone) => zone?.shape === "polygon" && Array.isArray(zone.vertices) && zone.vertices.length >= 4;
const isCircleZone = (zone) =>
  fmt.isFiniteNumber(zone?.center_lat) && fmt.isFiniteNumber(zone?.center_lng) && zone.radius_m > 0;
/** Distinct vertices of a polygon zone (its ring repeats the first one at the end). */
const zoneVertexCount = (zone) => poly.openRing(zone.vertices).length;
const hasLocation = (item) => fmt.isFiniteNumber(item?.latitude) && fmt.isFiniteNumber(item?.longitude);

/** Drop the one-time token so it is never kept in application state. */
function sanitizeDevice(device) {
  const { device_token: _token, ...rest } = device;
  return rest;
}

// Controllers --------------------------------------------------------------------------

const zoneEditor = createZoneEditor({
  map,
  elements: {
    banner: $("draw-banner"),
    bannerText: $("draw-banner-text"),
    useCenter: $("draw-center"),
    cancel: $("draw-cancel"),
    card: $("zone-editor"),
    title: $("zone-editor-title"),
    device: $("zone-editor-device"),
    form: $("zone-form"),
    name: $("zone-name"),
    radius: $("zone-radius"),
    range: $("zone-radius-range"),
    rangeValue: $("zone-radius-value"),
    coords: $("zone-coords"),
    shapeControl: $("zone-shape"),
    shapeButtons: [...document.querySelectorAll("#zone-shape [data-shape]")],
    circleFields: $("zone-circle-fields"),
    polygonFields: $("zone-polygon-fields"),
    vertexCount: $("zone-vertex-count"),
    undo: $("zone-undo"),
    clear: $("zone-clear"),
    closeShape: $("zone-close-shape"),
    error: $("zone-error"),
    save: $("zone-save"),
    cancelCard: $("zone-cancel"),
  },
  onSave: saveZone,
  onChange: onZoneEditorChange,
});

const historyExplorer = createHistory({
  map,
  api,
  isCompact,
  onClose: () => setMode("live"),
  elements: {
    card: $("history-card"),
    device: $("history-device"),
    close: $("history-close"),
    presets: [...document.querySelectorAll("#history-presets [data-range]")],
    custom: $("history-custom"),
    form: $("history-form"),
    from: $("history-from"),
    to: $("history-to"),
    load: $("history-load"),
    statPoints: $("stat-points"),
    statDistance: $("stat-distance"),
    statDuration: $("stat-duration"),
    statAvg: $("stat-avg"),
    statMax: $("stat-max"),
    note: $("history-note"),
    playback: $("playback"),
    play: $("play-toggle"),
    speeds: [...document.querySelectorAll("#playback-speed [data-speed]")],
    scrubber: $("scrubber"),
    index: $("playback-index"),
    time: $("pb-time"),
    coords: $("pb-coords"),
    speed: $("pb-speed"),
    battery: $("pb-battery"),
  },
});

const community = createCommunity({
  map,
  layer: communityLayer,
  elements: {
    toggle: $("community-toggle"),
    toggleCount: $("community-count"),
    lostFilter: $("lost-filter"),
    lostCount: $("lost-count"),
    list: $("community-list"),
    empty: $("community-empty"),
    panelCount: $("community-panel-count"),
    panelLost: $("community-panel-lost"),
  },
  onBeforeFocus: () => {
    // Looking at someone else's pet: do not snap back to the selected device.
    if (state.mode === "history") setMode("live", { focus: false });
    setFollow(false);
    collapseSheet();
  },
});

const auth = createAuth({
  api,
  elements: {
    screen: $("auth-screen"),
    error: $("auth-error"),
    providers: $("auth-providers"),
    providersEmpty: $("auth-providers-empty"),
    demo: $("auth-demo"),
    demoList: $("auth-demo-list"),
    demoEmpty: $("auth-demo-empty"),
    demoCommand: $("auth-demo-command"),
    demoCopy: $("auth-demo-copy"),
    accountBar: $("account-bar"),
    accountAvatar: $("account-avatar"),
    accountName: $("account-name"),
    adminLink: $("admin-link"),
    switchWrap: $("account-switch-wrap"),
    switchSelect: $("account-switch"),
    signOut: $("sign-out"),
  },
  onAuthenticated: () => startSession(),
  onSwitchUser: (email) => switchUser(email),
  onSignOut: () => signOut(),
  showToast: (text, options) => showToast(text, options),
});

// Device views --------------------------------------------------------------------------

function createView(device) {
  const color = DEVICE_COLORS[state.nextColor++ % DEVICE_COLORS.length];
  const view = {
    device: sanitizeDevice(device),
    color,
    /** zone id -> { zone, layer } (an L.Circle or an L.Polygon) */
    zones: new Map(),
    /** zone id -> { inside, distance_m } for the latest fix (active zones only) */
    zoneStatus: new Map(),
    latest: null,
    /** Trail points sorted by time: { time, latlng } */
    points: [],
    seen: new Set(),
    trail: L.polyline([], { color, weight: 3, opacity: 0.75, interactive: false }).addTo(liveLayer),
    accuracy: null,
    marker: null,
    halo: null,
    card: null,
    configRequested: false,
    /** Whether the lost visuals were last rendered as actively lost. */
    lostShown: isActivelyLost(device),
  };
  view.card = createCard(view);
  return view;
}

function createCard(view) {
  const select = () => selectDevice(view.device.id, { focus: true });
  const refs = {
    name: h("span", { className: "device__name" }, view.device.name),
    lost: h(
      "span",
      { className: "lost-chip", hidden: true, title: "Reported lost: shown on the community map unless Private" },
      icon("siren", { size: 11 }),
      "LOST",
    ),
    mode: h("span", { className: "mode-chip", hidden: true }),
    sharing: h("span", { className: "sharing-chip", hidden: true }),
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
    h("div", { className: "device__title" }, refs.name, refs.lost, refs.mode, refs.sharing),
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

/**
 * The active zone nearest to the latest fix, by the server's distance_m: from
 * the center of a circle, from the boundary of a polygon (0 inside it).
 */
function nearestZone(view) {
  let nearest = null;
  for (const [zoneId, status] of view.zoneStatus) {
    const entry = view.zones.get(zoneId);
    if (!entry) continue;
    if (!nearest || status.distance_m < nearest.status.distance_m) nearest = { zone: entry.zone, status };
  }
  return nearest;
}

function batteryIsLow(view) {
  const battery = view.latest?.battery_pct;
  const tier = view.device.battery_tier;
  return (fmt.isFiniteNumber(battery) && battery < BATTERY_LOW_PCT) || tier === "low" || tier === "critical";
}

function renderCard(view) {
  const { root, refs } = view.card;
  const status = deviceStatus(view);
  refs.badge.textContent = status.label;
  refs.badge.className = `badge badge--${status.key}`;

  // Lost state (red, pulsing) and tracking cadence (LIVE / ECO chip) are
  // independent: Live is private high-frequency tracking, not a lost report.
  const lost = isLostView(view);
  refs.lost.hidden = !lost;
  root.classList.toggle("device--lost", lost);
  const mode = trackingMode(view);
  refs.mode.hidden = mode !== "live" && mode !== "eco";
  refs.mode.className = `mode-chip mode-chip--${mode}`;
  if (mode === "live") {
    refs.mode.replaceChildren(h("span", { className: "mode-chip__dot" }), "LIVE");
    refs.mode.title = "Live tracking: private high-frequency reporting";
  } else {
    refs.mode.replaceChildren(icon("leaf", { size: 11 }), "ECO");
    refs.mode.title = "Eco tracking: reports less often to save battery";
  }
  renderSharingChip(view);

  refs.battery.textContent = fmt.formatBattery(view.latest);
  refs.batteryMetric.classList.toggle("metric--low", batteryIsLow(view));
  const tier = view.device.battery_tier;
  if (typeof tier === "string" && tier) refs.battery.title = `Battery tier: ${tier}`;
  else refs.battery.removeAttribute("title");

  const nearest = nearestZone(view);
  if (nearest && isPolygonZone(nearest.zone)) {
    const { zone, status } = nearest;
    const shape = `polygon, ${zoneVertexCount(zone)} vertices`;
    refs.distance.textContent = status.inside
      ? `Inside · ${zone.name}`
      : `${fmt.formatDistance(status.distance_m)} · ${zone.name}`;
    refs.distance.title = status.inside
      ? `Inside ${zone.name} (${shape})`
      : `${fmt.formatDistance(status.distance_m)} outside the boundary of ${zone.name} (${shape})`;
  } else if (nearest) {
    refs.distance.textContent = `${fmt.formatDistance(nearest.status.distance_m)} · ${nearest.zone.name}`;
    refs.distance.title = `${fmt.formatDistance(nearest.status.distance_m)} from the center of ${nearest.zone.name} (radius ${fmt.formatDistance(nearest.zone.radius_m)})`;
  } else {
    refs.distance.textContent = "—";
    refs.distance.removeAttribute("title");
  }

  renderLastFix(view);
  root.classList.toggle("device--selected", view.device.id === state.selectedId);
}

/**
 * Card chip for pets that are not always on the community map. While a
 * `lost_only` pet is reported lost the LOST chip says it all.
 */
function renderSharingChip(view) {
  const chip = view.card.refs.sharing;
  const visibility = view.device.map_visibility;
  const shown = visibility === "private" || (visibility === "lost_only" && !isLostView(view));
  chip.hidden = !shown;
  if (!shown) return;
  chip.className = `sharing-chip sharing-chip--${visibility}`;
  chip.title =
    visibility === "private"
      ? "Private: never shown on the community map, not even when reported lost"
      : "Lost only: shown on the community map only while reported lost";
  chip.replaceChildren(icon(visibility === "private" ? "lock" : "siren", { size: 11 }), SHARING_LABELS[visibility]);
}

function renderLastFix(view) {
  const { lastFix } = view.card.refs;
  if (view.latest) {
    lastFix.textContent = fmt.formatAgo(view.latest.recorded_at);
    lastFix.title = fmt.formatTime(view.latest.recorded_at);
  } else {
    lastFix.textContent = "—";
    lastFix.removeAttribute("title");
  }
}

function modeSummary(view) {
  const config = view.device.config;
  const mode = TRACKING_MODES[config?.tracking_mode];
  if (!config || !mode) return "—";
  return `${mode.label} · every ${fmt.formatInterval(config[mode.intervalKey])}`;
}

function buildPopup(view) {
  const point = view.latest;
  const rows = [
    ["Hardware ID", view.device.hardware_id],
    ["Tracking", modeSummary(view)],
    ...(view.device.is_lost === true ? [["Lost report", lostSummary(view.device)]] : []),
    ["Coordinates", fmt.formatCoordinates(point)],
    ["Battery", fmt.formatBattery(point)],
    ["Accuracy", fmt.formatAccuracy(point)],
    ["Speed", fmt.formatSpeed(point)],
    ["Recorded", point ? fmt.formatTime(point.recorded_at) : "—"],
  ];
  return h(
    "div",
    { className: "popup" },
    h(
      "div",
      { className: "popup__title" },
      view.device.name,
      isLostView(view) ? h("span", { className: "lost-chip" }, icon("siren", { size: 11 }), "LOST") : null,
      isLiveCadence(view)
        ? h("span", { className: "mode-chip mode-chip--live" }, h("span", { className: "mode-chip__dot" }), "LIVE")
        : null,
    ),
    h("dl", {}, rows.flatMap(([label, value]) => [h("dt", {}, label), h("dd", {}, value)])),
  );
}

// Safe zones on the map --------------------------------------------------------------

function zoneStatusKey(view, zone) {
  if (!zoneActive(zone)) return "paused";
  const status = view.zoneStatus.get(zone.id);
  if (!status) return "unknown";
  return status.inside ? "inside" : "outside";
}

const ZONE_STATUS_LABELS = { paused: "Paused", inside: "Inside", outside: "Outside", unknown: "No fix yet" };

/** "Polygon · 5 vertices" or "150 m radius". */
function zoneShapeSummary(zone) {
  return isPolygonZone(zone)
    ? `Polygon · ${zoneVertexCount(zone)} vertices`
    : `${fmt.formatDistance(zone.radius_m)} radius`;
}

/** Where the latest fix is relative to a zone, phrased for its shape; null when there is nothing to add. */
function zoneDistanceLabel(zone, status) {
  if (!status || !fmt.isFiniteNumber(status.distance_m)) return null;
  if (isPolygonZone(zone)) {
    return status.inside ? null : `${fmt.formatDistance(status.distance_m)} outside the boundary`;
  }
  return `${fmt.formatDistance(status.distance_m)} from center`;
}

function zoneTooltip(view, zoneId) {
  const entry = view.zones.get(zoneId);
  if (!entry) return h("span");
  const zone = entry.zone;
  const status = view.zoneStatus.get(zoneId);
  const key = zoneStatusKey(view, zone);
  const distance = zoneDistanceLabel(zone, status);
  const detail =
    key === "paused"
      ? "Paused · not monitored"
      : status
        ? [status.inside ? "Inside" : "Outside", distance].filter(Boolean).join(" · ")
        : "No fix yet";
  const shape = isPolygonZone(zone)
    ? `Polygon · ${zoneVertexCount(zone)} vertices`
    : `Radius ${fmt.formatDistance(zone.radius_m)}`;
  return h(
    "div",
    { className: "zone-tooltip" },
    h("strong", {}, zone.name),
    h("span", {}, `${shape} · ${view.device.name}`),
    h("span", {}, detail),
  );
}

function styleZone(view, zoneId) {
  const entry = view.zones.get(zoneId);
  if (!entry) return;
  const key = zoneStatusKey(view, entry.zone);
  const color = ZONE_COLORS[key];
  const editing = zoneEditor.isEditing(view.device.id, zoneId);
  const paused = key === "paused";
  entry.layer.setStyle({
    color,
    fillColor: color,
    dashArray: paused ? "6 6" : null,
    opacity: editing ? 0.25 : 0.9,
    fillOpacity: editing ? 0.02 : paused ? 0.05 : 0.12,
  });
}

/** Client-side inside/outside estimate, replaced by the server's on the next fix. */
function localZoneStatus(point, zone) {
  if (isPolygonZone(zone)) {
    const inside = poly.containsPoint(zone.vertices, point.latitude, point.longitude);
    const distance_m = inside ? 0 : poly.distanceToPolygonMeters(zone.vertices, point.latitude, point.longitude);
    return { inside, distance_m };
  }
  const distance_m = fmt.distanceMeters(point.latitude, point.longitude, zone.center_lat, zone.center_lng);
  return { inside: distance_m <= zone.radius_m, distance_m };
}

function refreshZoneStatus(view, zoneId) {
  const entry = view.zones.get(zoneId);
  if (entry && view.latest && zoneActive(entry.zone)) {
    view.zoneStatus.set(zoneId, localZoneStatus(view.latest, entry.zone));
  } else {
    view.zoneStatus.delete(zoneId);
  }
}

function recomputeLocalStatuses(view) {
  view.zoneStatus = new Map();
  for (const zoneId of view.zones.keys()) refreshZoneStatus(view, zoneId);
}

/** Polygon ring for drawing, with continuous longitudes across the antimeridian. */
function zoneLatLngs(zone) {
  return poly.unwrapLongitudes(poly.openRing(zone.vertices)).map(({ lat, lng }) => [lat, lng]);
}

/** The map layer of a zone: an L.Polygon or an L.Circle, or null for malformed data. */
function createZoneLayer(zone) {
  const style = { pane: "zones", weight: 2, opacity: 0.9, fillOpacity: 0.12 };
  if (isPolygonZone(zone)) return L.polygon(zoneLatLngs(zone), style);
  if (isCircleZone(zone)) return L.circle([zone.center_lat, zone.center_lng], { ...style, radius: zone.radius_m });
  return null;
}

function addZone(view, zone) {
  if (!zone || view.zones.has(zone.id)) return false;
  const layer = createZoneLayer(zone);
  if (!layer) return false;
  layer.bindTooltip(() => zoneTooltip(view, zone.id), { sticky: true });
  layer.on("click", () => {
    if (!zoneEditor.isActive()) selectDevice(view.device.id, { focus: false });
  });
  layer.addTo(map);
  view.zones.set(zone.id, { zone, layer });
  refreshZoneStatus(view, zone.id);
  styleZone(view, zone.id);
  return true;
}

function updateZone(view, zone) {
  const entry = view.zones.get(zone.id);
  if (!entry) return addZone(view, zone);
  const polygon = isPolygonZone(zone);
  const sameKind = polygon ? entry.layer instanceof L.Polygon : entry.layer instanceof L.Circle;
  if (!sameKind || !(polygon || isCircleZone(zone))) {
    // Shapes are fixed on creation; rebuild rather than guess on odd data.
    removeZone(view, zone.id);
    return addZone(view, zone);
  }
  entry.zone = zone;
  if (polygon) {
    entry.layer.setLatLngs(zoneLatLngs(zone));
  } else {
    entry.layer.setLatLng([zone.center_lat, zone.center_lng]);
    entry.layer.setRadius(zone.radius_m);
  }
  refreshZoneStatus(view, zone.id);
  styleZone(view, zone.id);
  return true;
}

function removeZone(view, zoneId) {
  const entry = view.zones.get(zoneId);
  if (!entry) return false;
  entry.layer.remove();
  view.zones.delete(zoneId);
  view.zoneStatus.delete(zoneId);
  return true;
}

// Live trail and marker ----------------------------------------------------------------

/** Add a fix to the trail. Returns false if it was already there. */
function addTrailPoint(view, point) {
  const time = fmt.timeOf(point.recorded_at);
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
  return !view.latest || fmt.timeOf(point.recorded_at) >= fmt.timeOf(view.latest.recorded_at);
}

/** Show a pulsing halo around your own pets while they are reported lost. */
function syncHalo(view) {
  if (isLostView(view) && view.latest) {
    const latlng = [view.latest.latitude, view.latest.longitude];
    if (!view.halo) {
      view.halo = L.circleMarker(latlng, {
        pane: "fixes",
        radius: 22,
        className: "lost-halo",
        color: LOST_COLOR,
        weight: 2,
        fillColor: LOST_COLOR,
        fillOpacity: 0.2,
        interactive: false,
      }).addTo(liveLayer);
      view.marker?.bringToFront();
    } else {
      view.halo.setLatLng(latlng);
    }
  } else if (view.halo) {
    liveLayer.removeLayer(view.halo);
    view.halo = null;
  }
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
    view.marker.on("click", () => {
      if (!zoneEditor.isActive()) selectDevice(view.device.id, { focus: false });
    });
    view.marker.addTo(liveLayer);
  } else {
    view.marker.setLatLng(latlng);
  }
  if (view.marker.isPopupOpen()) view.marker.getPopup().update();

  if (fmt.isFiniteNumber(point.accuracy_m) && point.accuracy_m > 0) {
    if (!view.accuracy) {
      view.accuracy = L.circle(latlng, {
        radius: point.accuracy_m,
        color: view.color,
        weight: 1,
        opacity: 0.5,
        fillColor: view.color,
        fillOpacity: 0.1,
        interactive: false,
      }).addTo(liveLayer);
    } else {
      view.accuracy.setLatLng(latlng).setRadius(point.accuracy_m);
    }
  } else if (view.accuracy) {
    liveLayer.removeLayer(view.accuracy);
    view.accuracy = null;
  }

  syncHalo(view);
  for (const zoneId of view.zones.keys()) styleZone(view, zoneId);
  renderCard(view);
  if (view.device.id === state.selectedId) renderZoneRows(view);
}

function addView(view, { prepend }) {
  state.views.set(view.device.id, view);
  if (prepend) ui.devices.prepend(view.card.root);
  else ui.devices.append(view.card.root);
  styleSelection(view);
}

function removeView(view) {
  // Layers must leave the group itself: removing them from the map would let
  // them reappear the next time the live layer is shown.
  for (const layer of [view.trail, view.marker, view.accuracy, view.halo]) {
    if (layer) liveLayer.removeLayer(layer);
  }
  for (const { layer } of view.zones.values()) layer.remove();
  view.card.root.remove();
  state.views.delete(view.device.id);
}

function renderDeviceList() {
  const count = state.views.size;
  ui.deviceCount.textContent = count > 0 ? String(count) : "";
  ui.empty.hidden = count > 0 || !state.snapshotLoaded;
}

// Selection and camera ------------------------------------------------------------------

function selectDevice(id, { focus }) {
  const view = state.views.get(id);
  if (!view) return;
  const changed = state.selectedId !== id;
  state.selectedId = id;
  if (state.mode === "live") setFollow(true);
  for (const each of state.views.values()) styleSelection(each);
  if (changed) {
    state.intervalsDirty = false;
    state.intervalsServerError = null;
    if (zoneEditor.isActive() && zoneEditor.deviceId !== id) zoneEditor.close();
    if (state.mode === "history") historyExplorer.enter(view);
  }
  renderInspector();
  ensureConfig(view);
  if (focus && state.mode === "live") focusView(view);
}

/** Emphasise the selected device's card, trail and marker. */
function styleSelection(view) {
  const selected = view.device.id === state.selectedId;
  view.card.root.classList.toggle("device--selected", selected);
  view.card.root.setAttribute("aria-pressed", String(selected));
  view.trail.setStyle({ opacity: selected ? 0.9 : 0.4, weight: selected ? 4 : 3 });
  view.marker?.setRadius(selected ? 11 : 8);
  if (selected) view.marker?.bringToFront();
}

/** Pick a device when none is selected (or the selected one is gone). */
function ensureSelection() {
  if (state.selectedId && state.views.has(state.selectedId)) {
    for (const view of state.views.values()) styleSelection(view);
    renderInspector();
    return;
  }
  state.selectedId = null;
  const views = [...state.views.values()];
  const choice = views.find((view) => view.latest) ?? views[0];
  if (choice) selectDevice(choice.device.id, { focus: false });
  else renderInspector();
}

function focusView(view) {
  if (!view) return false;
  if (view.latest) {
    map.setView(
      [view.latest.latitude, view.latest.longitude],
      Math.max(map.getZoom(), state.viewInitialized ? 15 : FIX_ZOOM),
    );
  } else if (view.zones.size > 0) {
    const bounds = L.latLngBounds([]);
    for (const { layer } of view.zones.values()) bounds.extend(layer.getBounds());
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
  const view = selectedView();
  if (state.follow && state.mode === "live" && view?.latest) {
    map.panTo([view.latest.latitude, view.latest.longitude]);
  }
});

// Dragging the map means the user wants to look elsewhere.
map.on("dragstart", () => setFollow(false));

// Live / History map mode ----------------------------------------------------------------

function setMode(mode, { focus = true } = {}) {
  if (mode === state.mode) return;
  if (mode === "history") {
    const view = selectedView();
    if (!view) {
      showToast("Select a device to explore its history.");
      return;
    }
    zoneEditor.close();
    state.mode = "history";
    liveLayer.remove();
    community.setSuspended(true);
    historyExplorer.enter(view);
    collapseSheet();
  } else {
    state.mode = "live";
    historyExplorer.exit();
    liveLayer.addTo(map);
    community.setSuspended(false);
    for (const view of state.views.values()) styleSelection(view);
    setFollow(true);
    if (focus) focusView(selectedView());
  }
  renderModeSwitch();
}

function renderModeSwitch() {
  const history = state.mode === "history";
  ui.viewLive.setAttribute("aria-pressed", String(!history));
  ui.viewHistory.setAttribute("aria-pressed", String(history));
  ui.viewHistory.disabled = !selectedView();
  ui.mapArea.dataset.mode = state.mode;
  ui.follow.disabled = history;
  renderLiveChip();
}

ui.viewLive.addEventListener("click", () => setMode("live"));
ui.viewHistory.addEventListener("click", () => setMode("history"));

/**
 * Devices for the map badge: your pets that are reported lost, or (when none
 * is) your pets on Live tracking.
 */
function chipViews() {
  const views = [...state.views.values()];
  const lost = views.filter(isLostView);
  return lost.length > 0 ? { lost: true, views: lost } : { lost: false, views: views.filter(isLiveCadence) };
}

/** Map badge listing your lost pets, else your pets on Live tracking. */
function renderLiveChip() {
  const { lost, views } = chipViews();
  ui.liveChip.hidden = views.length === 0 || state.mode !== "live";
  if (views.length === 0) return;
  const selected = views.find((view) => view.device.id === state.selectedId) ?? views[0];
  ui.liveChip.classList.toggle("live-chip--lost", lost);
  ui.liveChipLabel.replaceChildren(
    lost ? "LOST" : "LIVE",
    h("span", { className: "live-chip__label-rest" }, lost ? " PET" : " TRACKING"),
  );
  ui.liveChipName.textContent =
    views.length === 1 ? selected.device.name : `${selected.device.name} +${views.length - 1}`;
  const names = views.map((view) => view.device.name).join(", ");
  ui.liveChip.title = lost ? `Reported lost: ${names}` : `Live tracking (private): ${names}`;
}

ui.liveChip.addEventListener("click", () => {
  const { views } = chipViews();
  if (views.length === 0) return;
  // Cycle through the listed devices on repeated clicks.
  const index = views.findIndex((view) => view.device.id === state.selectedId);
  const next = views[(index + 1) % views.length];
  selectDevice(next.device.id, { focus: true });
});

// Inspector: selected device -------------------------------------------------------------

function renderInspector() {
  const view = selectedView();
  ui.inspector.hidden = !view;
  renderModeSwitch();
  if (!view) {
    state.zoneRows.clear();
    state.zoneRowsDeviceId = null;
    ui.zoneList.replaceChildren();
    return;
  }
  ui.inspectorColor.style.background = view.color;
  ui.inspectorName.textContent = view.device.name;
  ui.inspectorHardware.textContent = view.device.hardware_id;
  renderInspectorMeta(view);
  renderLostControl(view);
  renderModeControl(view);
  renderSharing(view);
  renderIntervals(view);
  renderZoneRows(view);
}

function renderInspectorMeta(view) {
  const parts = [];
  if (view.device.created_at) parts.push(`Added ${fmt.formatTime(view.device.created_at).slice(0, 10)}`);
  if (view.device.has_token === true) parts.push("Token provisioned");
  else if (view.device.has_token === false) parts.push("No token: rotate to issue one");
  ui.inspectorMeta.textContent = parts.join(" · ");
}

/** Fetch the tracking config of devices listed without one. */
function ensureConfig(view) {
  if (!view || view.device.config || view.configRequested) return;
  view.configRequested = true;
  const id = view.device.id;
  api
    .getConfig(id)
    .then((config) => applyConfig(withDeviceId(config, id)))
    .catch(() => {
      // Older backends have no config endpoint; the controls stay neutral.
    });
}

function withDeviceId(config, deviceId) {
  if (!config || typeof config !== "object") return null;
  return { ...config, device_id: config.device_id ?? deviceId };
}

/**
 * Apply a DeviceConfig from REST or the `config_updated` event. Older
 * versions are ignored, so out-of-order delivery cannot roll the UI back.
 */
function applyConfig(config) {
  if (!config) return;
  const view = state.views.get(config.device_id);
  if (!view) return;
  const current = view.device.config;
  if (
    current &&
    Number.isFinite(current.config_version) &&
    Number.isFinite(config.config_version) &&
    config.config_version < current.config_version
  ) {
    return;
  }
  const previousMode = current?.tracking_mode;
  view.device = { ...view.device, config };
  renderCard(view);
  syncHalo(view);
  renderLiveChip();
  if (view.marker?.isPopupOpen()) view.marker.getPopup().update();
  if (view.device.id === state.selectedId) {
    renderModeControl(view);
    renderSharing(view);
    renderIntervals(view);
  }
  if (previousMode && previousMode !== config.tracking_mode) announceMode(view, config);
}

function announceMode(view, config) {
  const mode = TRACKING_MODES[config.tracking_mode];
  if (!mode) return;
  const interval = fmt.formatInterval(config[mode.intervalKey]);
  const name = view.device.name;
  if (config.tracking_mode === "live" && isLostView(view)) {
    showToast(`${name} is reported lost: its collar now reports every ${interval}.`, { tone: "live" });
  } else if (config.tracking_mode === "live") {
    showToast(
      `${name} is on Live tracking: it reports every ${interval}. Live is private: it does not report ${name} lost or share its location.`,
      { tone: "live" },
    );
  } else if (config.tracking_mode === "eco") {
    showToast(`${name} switched to Eco mode (every ${interval}) to save battery.`, { tone: "success" });
  } else {
    showToast(`${name} is back to Normal tracking (every ${interval}).`, { tone: "success" });
  }
}

function renderModeControl(view) {
  const config = view.device.config;
  const mode = config?.tracking_mode ?? null;
  const pending = state.pendingMode?.deviceId === view.device.id ? state.pendingMode.mode : null;
  const shown = pending ?? mode;
  for (const button of ui.modeButtons) {
    const buttonMode = button.dataset.mode;
    button.setAttribute("aria-pressed", String(shown === buttonMode));
    button.classList.toggle("is-pending", pending === buttonMode);
  }
  ui.modeControl.dataset.mode = shown ?? "";
  ui.modeControl.setAttribute("aria-busy", String(Boolean(pending)));

  // Cadence only: being reported lost is shown by the Lost pet control.
  const live = mode === "live";
  ui.liveBanner.hidden = !live;
  if (live) {
    ui.liveBannerText.textContent = `Reporting every ${fmt.formatInterval(config.live_interval_s)} · private, does not report ${view.device.name} lost`;
  }

  if (!config) {
    ui.modeStatus.textContent = "Tracking configuration not available yet.";
    return;
  }
  const interval = config[TRACKING_MODES[mode]?.intervalKey];
  ui.modeStatus.replaceChildren(
    h("span", { className: "version-pill", title: "Configuration version" }, `v${config.config_version ?? "?"}`),
    h("span", {}, `${fmt.formatInterval(interval)} interval`),
    h("span", { className: "mode-status__hint" }, pending ? "Applying..." : "Collar applies it at its next check-in"),
  );
}

async function setTrackingMode(mode) {
  const view = selectedView();
  if (!view || state.pendingMode || !TRACKING_MODES[mode]) return;
  if (trackingMode(view) === mode) return;
  const deviceId = view.device.id;
  state.pendingMode = { deviceId, mode };
  renderModeControl(view);
  try {
    const config = await api.patchConfig(deviceId, { tracking_mode: mode });
    applyConfig(withDeviceId(config, deviceId));
  } catch (error) {
    showToast(`Could not switch ${view.device.name} to ${TRACKING_MODES[mode].label}: ${error.message}`, {
      tone: "danger",
    });
  } finally {
    state.pendingMode = null;
    const current = state.views.get(deviceId);
    if (current && deviceId === state.selectedId) renderModeControl(current);
  }
}

ui.modeControl.addEventListener("click", (event) => {
  const button = event.target.closest("[data-mode]");
  if (button) setTrackingMode(button.dataset.mode);
});

// Community map sharing -------------------------------------------------------------------

function sharingHelp(view, visibility, approximate) {
  const name = view.device.name;
  const lost = isLostView(view);
  switch (visibility) {
    case "private":
      return `Only you can see ${name}. It never appears on the community map, not even when reported lost.`;
    case "lost_only":
      return lost
        ? `${name} is reported lost, so other users see its exact location right now. It is hidden again once you mark it as found or the report expires.`
        : `Hidden from other users unless you report ${name} lost; then its exact location is shared until it is found or the report expires.`;
    default:
      if (lost) return `${name} is reported lost, so other users see its exact location right now.`;
      return approximate
        ? "Blurs position to a ~150 m area for other users. Exact coordinates are shared only while the pet is reported lost."
        : `Other users always see ${name}'s exact location, including at home.`;
  }
}

function renderSharing(view) {
  if (!view) return;
  const device = view.device;
  const pending = state.pendingSharing?.deviceId === device.id ? state.pendingSharing.patch : null;
  const visibility = pending?.map_visibility ?? device.map_visibility ?? "lost_only";
  const approximate = pending?.approximate_location ?? device.approximate_location ?? true;
  for (const button of ui.sharingButtons) {
    const value = button.dataset.visibility;
    button.setAttribute("aria-pressed", String(value === visibility));
    button.classList.toggle("is-pending", pending?.map_visibility === value);
  }
  ui.sharingControl.dataset.visibility = visibility;
  ui.sharingControl.setAttribute("aria-busy", String(Boolean(pending)));
  ui.approximateToggle.checked = approximate;
  // Only `community` pets that are not lost are ever shown approximately.
  ui.approximateToggle.disabled = Boolean(pending) || visibility !== "community";
  ui.sharingHelp.textContent = sharingHelp(view, visibility, approximate);
}

function sharingConfirmation(device) {
  const name = device.name;
  switch (device.map_visibility) {
    case "private":
      return `${name} is now private: hidden from the community map, even when reported lost.`;
    case "lost_only":
      return `${name} is now shown to other users only while reported lost.`;
    default:
      return device.approximate_location
        ? `${name} is shared with the community at a ~150 m area.`
        : `${name} is shared with the community at its exact location.`;
  }
}

async function setSharing(patch) {
  const view = selectedView();
  if (!view || state.pendingSharing) return;
  const changed = Object.entries(patch).some(([key, value]) => view.device[key] !== value);
  if (!changed) return;
  const deviceId = view.device.id;
  const name = view.device.name;
  const generation = state.sessionGeneration;
  state.pendingSharing = { deviceId, patch };
  renderSharing(view);
  try {
    const updated = await api.patchSharing(deviceId, patch);
    if (generation !== state.sessionGeneration) return;
    onDeviceUpdated(updated);
    showToast(sharingConfirmation(state.views.get(deviceId)?.device ?? updated), { tone: "success" });
  } catch (error) {
    if (generation !== state.sessionGeneration) return;
    showToast(`Could not update sharing for ${name}: ${error.message}`, { tone: "danger" });
  } finally {
    if (generation === state.sessionGeneration) {
      state.pendingSharing = null;
      const current = state.views.get(deviceId);
      if (current && deviceId === state.selectedId) renderSharing(current);
    }
  }
}

ui.sharingControl.addEventListener("click", (event) => {
  const button = event.target.closest("[data-visibility]");
  if (button && SHARING_LABELS[button.dataset.visibility]) setSharing({ map_visibility: button.dataset.visibility });
});
ui.approximateToggle.addEventListener("change", () => {
  const view = selectedView();
  const desired = ui.approximateToggle.checked;
  // Show the stored value until the server confirms the change.
  if (view) ui.approximateToggle.checked = view.device.approximate_location !== false;
  setSharing({ approximate_location: desired });
});

// Lost pet report ---------------------------------------------------------------------------
//
// Reporting a pet lost is its own action, separate from the Live tracking
// mode: the server shares the pet's exact location on the community map
// (unless sharing is Private) until the report expires or the pet is marked
// as found, and switches the collar to Live cadence.

/** Time left, rounded to the minute: "23 h 59 min", "45 min". */
function formatRemaining(ms) {
  if (!Number.isFinite(ms) || ms <= 0) return "a moment";
  if (ms < 60_000) return "less than a minute";
  return fmt.formatDuration(Math.round(ms / 60_000) * 60_000);
}

/** Local date and time without seconds: "2026-12-18 14:05". */
const formatClock = (iso) => fmt.formatTime(iso).slice(0, 16);

/** "Expires in 23 h 59 min (2026-12-18 14:05)" or "Expired 2 h ago". */
function lostSummary(device) {
  const expires = device.lost_expires_at;
  if (!expires) return isActivelyLost(device) ? "Reported lost" : "—";
  return isActivelyLost(device)
    ? `Expires in ${formatRemaining(Date.parse(expires) - Date.now())} (${formatClock(expires)})`
    : `Expired ${fmt.formatAgo(expires)}`;
}

function renderLostControl(view) {
  const device = view.device;
  const name = device.name;
  const status = lostState(device);
  const pending = state.pendingLost?.deviceId === device.id ? state.pendingLost.action : null;
  const isPrivate = device.map_visibility === "private";

  ui.lostControl.dataset.state = status;
  ui.lostControl.setAttribute("aria-busy", String(Boolean(pending)));
  ui.inspector.classList.toggle("inspector--lost", status === "active");

  ui.lostTitle.hidden = status === "idle";
  if (status === "active") {
    ui.lostTitle.textContent = "Reported lost";
    ui.lostDetail.textContent = `${lostSummary(device)} · ${
      isPrivate ? "Private: not shown on the community map" : "Exact location shown on the community map"
    }`;
  } else if (status === "expired") {
    ui.lostTitle.textContent = "Lost report expired";
    ui.lostDetail.textContent = `${lostSummary(device)}. ${name} is no longer shown as lost on the community map.`;
  } else {
    ui.lostTitle.textContent = "";
    ui.lostDetail.textContent = isPrivate
      ? `Missing? Report ${name} lost to switch its collar to Live tracking. Sharing is Private, so other users will not see it.`
      : `Missing? Report ${name} lost to show its exact location to other users on the community map for 24 h.`;
  }

  ui.lostReport.hidden = status === "active";
  ui.lostReport.disabled = Boolean(pending);
  ui.lostReport.replaceChildren(
    icon("siren", { size: 14 }),
    pending === "report" ? "Reporting..." : status === "expired" ? "Report Lost again" : "Report Lost",
  );
  ui.lostFound.hidden = status === "idle";
  ui.lostFound.disabled = Boolean(pending);
  ui.lostFound.replaceChildren(icon("check", { size: 14 }), pending === "found" ? "Saving..." : "Mark as Found");
}

function lostConfirmation(view) {
  const device = view.device;
  const name = device.name;
  const interval = device.config?.live_interval_s;
  const every = fmt.isFiniteNumber(interval) ? ` (every ${fmt.formatInterval(interval)})` : "";
  const cadence =
    trackingMode(view) === "live"
      ? `Its collar stays on Live tracking${every}.`
      : `Its collar will switch to Live tracking${every}.`;
  if (device.map_visibility === "private") {
    return `${name}'s sharing is Private, so it will not appear on the community map, not even while reported lost. ${cadence} The report lasts 24 hours; you can mark ${name} as found at any time.`;
  }
  return `For the next 24 hours, other users will see ${name}'s exact location on the community map so they can help find it. ${cadence} You can mark ${name} as found at any time.`;
}

/** Re-render a device whose lost report changed (or was changed by a request). */
function renderLostChange(deviceId) {
  const view = state.views.get(deviceId);
  if (!view) return;
  view.lostShown = isLostView(view);
  renderCard(view);
  syncHalo(view);
  renderLiveChip();
  if (view.marker?.isPopupOpen()) view.marker.getPopup().update();
  if (deviceId === state.selectedId) {
    renderLostControl(view);
    renderSharing(view);
  }
}

async function reportLost() {
  const view = selectedView();
  if (!view || state.pendingLost) return;
  const deviceId = view.device.id;
  const name = view.device.name;
  const again = lostState(view.device) === "expired";
  const confirmed = await confirmAction({
    title: again ? `Report ${name} lost again?` : `Report ${name} as lost?`,
    message: lostConfirmation(view),
    confirmLabel: again ? "Report Lost again" : "Report Lost",
  });
  if (!confirmed || state.pendingLost || !state.views.has(deviceId)) return;
  const generation = state.sessionGeneration;
  state.pendingLost = { deviceId, action: "report" };
  renderLostChange(deviceId);
  try {
    const updated = await api.markLost(deviceId);
    if (generation !== state.sessionGeneration) return;
    onDeviceUpdated(updated);
    const device = state.views.get(deviceId)?.device ?? updated ?? {};
    const until = device.lost_expires_at ? `until ${formatClock(device.lost_expires_at)}` : "for 24 h";
    showToast(
      device.map_visibility === "private"
        ? `${name} is reported lost. Sharing is Private, so it stays off the community map.`
        : `${name} is reported lost: other users can see its exact location on the community map ${until}.`,
      { tone: "live" },
    );
  } catch (error) {
    if (generation !== state.sessionGeneration) return;
    showToast(`Could not report ${name} as lost: ${error.message}`, { tone: "danger" });
  } finally {
    if (generation === state.sessionGeneration) {
      state.pendingLost = null;
      renderLostChange(deviceId);
    }
  }
}

async function markFound() {
  const view = selectedView();
  if (!view || state.pendingLost) return;
  const deviceId = view.device.id;
  const name = view.device.name;
  const wasLive = isLiveCadence(view);
  const generation = state.sessionGeneration;
  state.pendingLost = { deviceId, action: "found" };
  renderLostChange(deviceId);
  try {
    const updated = await api.clearLost(deviceId);
    if (generation !== state.sessionGeneration) return;
    onDeviceUpdated(updated);
    const backToNormal = wasLive && trackingMode(state.views.get(deviceId)) === "normal";
    showToast(
      `${name} is marked as found and no longer shown as lost.${backToNormal ? " Tracking is back to Normal." : ""}`,
      { tone: "success" },
    );
  } catch (error) {
    if (generation !== state.sessionGeneration) return;
    showToast(`Could not mark ${name} as found: ${error.message}`, { tone: "danger" });
  } finally {
    if (generation === state.sessionGeneration) {
      state.pendingLost = null;
      renderLostChange(deviceId);
    }
  }
}

ui.lostReport.addEventListener("click", reportLost);
ui.lostFound.addEventListener("click", markFound);

/**
 * Lost reports expire on the server's clock without any event: re-render the
 * pets whose report just expired, and the selected pet's countdown.
 */
function refreshLostStates() {
  for (const view of state.views.values()) {
    if (isLostView(view) !== view.lostShown) renderLostChange(view.device.id);
  }
  const view = selectedView();
  if (view) renderLostControl(view);
}

// Advanced intervals ------------------------------------------------------------------------

function readIntervals() {
  const values = {};
  let error = null;
  for (const field of INTERVAL_FIELDS) {
    const input = ui.intervalInputs[field.key];
    const raw = input.value.trim();
    const value = Number(raw);
    let message = null;
    if (raw === "" || !Number.isInteger(value)) {
      message = `${field.label} interval must be a whole number of seconds.`;
    } else if (value < field.min || value > field.max) {
      message = `${field.label} interval must be between ${field.min} and ${field.max} s.`;
    }
    if (message) input.setAttribute("aria-invalid", "true");
    else input.removeAttribute("aria-invalid");
    error ??= message;
    values[field.key] = value;
  }
  if (!error && values.live_interval_s > values.normal_interval_s) {
    error = "The Live interval cannot be longer than the Normal interval.";
  } else if (!error && values.normal_interval_s > values.eco_interval_s) {
    error = "The Normal interval cannot be longer than the Eco interval.";
  }
  return { values, error };
}

function renderIntervals(view) {
  const config = view?.device.config;
  for (const field of INTERVAL_FIELDS) {
    const input = ui.intervalInputs[field.key];
    input.disabled = !config || state.intervalsSaving;
    if (!state.intervalsDirty) input.value = config && config[field.key] != null ? String(config[field.key]) : "";
  }
  updateIntervalsValidity();
}

function updateIntervalsValidity() {
  const config = selectedView()?.device.config;
  if (!config) {
    ui.intervalsSave.disabled = true;
    ui.intervalsReset.hidden = true;
    ui.intervalsError.hidden = true;
    return;
  }
  const { values, error } = readIntervals();
  const changed = INTERVAL_FIELDS.some((field) => values[field.key] !== config[field.key]);
  const message = error ?? state.intervalsServerError;
  ui.intervalsError.textContent = message ?? "";
  ui.intervalsError.hidden = !message;
  ui.intervalsSave.disabled = Boolean(error) || !changed || state.intervalsSaving;
  ui.intervalsSave.textContent = state.intervalsSaving ? "Saving..." : "Save intervals";
  ui.intervalsReset.hidden = !state.intervalsDirty;
}

for (const input of Object.values(ui.intervalInputs)) {
  input.addEventListener("input", () => {
    state.intervalsDirty = true;
    state.intervalsServerError = null;
    updateIntervalsValidity();
  });
}

ui.intervalsReset.addEventListener("click", () => {
  state.intervalsDirty = false;
  state.intervalsServerError = null;
  renderIntervals(selectedView());
});

ui.intervalsForm.addEventListener("submit", async (event) => {
  event.preventDefault();
  const view = selectedView();
  const config = view?.device.config;
  if (!config || state.intervalsSaving) return;
  const { values, error } = readIntervals();
  if (error) return;
  const patch = {};
  for (const field of INTERVAL_FIELDS) {
    if (values[field.key] !== config[field.key]) patch[field.key] = values[field.key];
  }
  if (Object.keys(patch).length === 0) return;

  const deviceId = view.device.id;
  state.intervalsSaving = true;
  state.intervalsServerError = null;
  renderIntervals(view);
  try {
    const updated = await api.patchConfig(deviceId, patch);
    state.intervalsDirty = false;
    applyConfig(withDeviceId(updated, deviceId));
    showToast(`Intervals saved for ${view.device.name} (v${updated?.config_version ?? "?"}).`, { tone: "success" });
  } catch (saveError) {
    state.intervalsServerError = saveError.message;
  } finally {
    state.intervalsSaving = false;
    if (deviceId === state.selectedId) renderIntervals(selectedView());
  }
});

// Inspector: safe zone list ------------------------------------------------------------------

function iconButton(name, label, onClick, { danger = false } = {}) {
  return h(
    "button",
    {
      type: "button",
      className: danger ? "icon-btn icon-btn--danger" : "icon-btn",
      title: label,
      "aria-label": label,
      onclick: (event) => {
        event.stopPropagation();
        onClick();
      },
    },
    icon(name),
  );
}

function createZoneRow(deviceId, zoneId) {
  const withView = (action) => () => {
    const view = state.views.get(deviceId);
    if (view?.zones.has(zoneId)) action(view, zoneId);
  };
  const refs = {
    dot: h("span", { className: "zone-row__dot", "aria-hidden": "true" }),
    name: h("div", { className: "zone-row__name" }),
    meta: h("div", { className: "zone-row__meta" }),
    focus: iconButton("focus", "Focus on map", withView(focusZone)),
    edit: iconButton("pencil", "Edit", withView(editZone)),
    toggle: iconButton("pause", "Pause", withView(toggleZone)),
    remove: iconButton("trash", "Delete", withView(deleteZone), { danger: true }),
  };
  const root = h(
    "li",
    { className: "zone-row" },
    refs.dot,
    h("div", { className: "zone-row__body" }, refs.name, refs.meta),
    h("div", { className: "zone-row__actions" }, refs.focus, refs.edit, refs.toggle, refs.remove),
  );
  return { root, refs };
}

function setButtonLabel(button, label) {
  button.title = label;
  button.setAttribute("aria-label", label);
}

function updateZoneRow(row, view, zone) {
  const { root, refs } = row;
  const key = zoneStatusKey(view, zone);
  const status = view.zoneStatus.get(zone.id);
  const busy = state.zoneBusy.has(zone.id);
  const editing = zoneEditor.isEditing(view.device.id, zone.id);
  const active = zoneActive(zone);

  root.className = `zone-row zone-row--${key}${editing ? " zone-row--editing" : ""}`;
  root.setAttribute("aria-busy", String(busy));
  refs.dot.title = ZONE_STATUS_LABELS[key];
  refs.name.textContent = zone.name;
  let meta = `${zoneShapeSummary(zone)} · ${ZONE_STATUS_LABELS[key]}`;
  const distance = active ? zoneDistanceLabel(zone, status) : null;
  if (distance) meta += ` · ${distance}`;
  if (editing) meta += " · editing";
  refs.meta.textContent = meta;
  refs.meta.title = meta;
  refs.name.title = zone.name;

  setButtonLabel(refs.focus, `Focus ${zone.name} on the map`);
  setButtonLabel(refs.edit, `Edit ${zone.name}`);
  setButtonLabel(refs.toggle, active ? `Pause ${zone.name}` : `Resume ${zone.name}`);
  setButtonLabel(refs.remove, `Delete ${zone.name}`);
  const toggleIcon = active ? "pause" : "play";
  if (refs.toggle.dataset.icon !== toggleIcon) {
    refs.toggle.dataset.icon = toggleIcon;
    refs.toggle.replaceChildren(icon(toggleIcon));
  }
  refs.edit.disabled = busy;
  refs.toggle.disabled = busy;
  refs.remove.disabled = busy;
}

/** Keyed update of the zone list, so rows (and focus) survive live updates. */
function renderZoneRows(view) {
  if (!view || view.device.id !== state.selectedId) return;
  if (state.zoneRowsDeviceId !== view.device.id) {
    state.zoneRows.clear();
    state.zoneRowsDeviceId = view.device.id;
    ui.zoneList.replaceChildren();
  }
  const zones = [...view.zones.values()]
    .map((entry) => entry.zone)
    .sort(
      (a, b) =>
        (fmt.timeOf(a.created_at) || 0) - (fmt.timeOf(b.created_at) || 0) || a.name.localeCompare(b.name),
    );

  for (const zoneId of [...state.zoneRows.keys()]) {
    if (!view.zones.has(zoneId)) {
      state.zoneRows.get(zoneId).root.remove();
      state.zoneRows.delete(zoneId);
    }
  }
  const ordered = zones.map((zone) => {
    let row = state.zoneRows.get(zone.id);
    if (!row) {
      row = createZoneRow(view.device.id, zone.id);
      state.zoneRows.set(zone.id, row);
    }
    updateZoneRow(row, view, zone);
    return row.root;
  });
  const current = [...ui.zoneList.children];
  if (ordered.length !== current.length || ordered.some((node, index) => node !== current[index])) {
    ui.zoneList.replaceChildren(...ordered);
  }
  ui.zoneCount.textContent = zones.length > 0 ? String(zones.length) : "";
  ui.zonesEmpty.hidden = zones.length > 0;
}

function focusZone(view, zoneId) {
  const entry = view.zones.get(zoneId);
  if (!entry) return;
  setFollow(false);
  map.fitBounds(entry.layer.getBounds(), { padding: [60, 60], maxZoom: FIX_ZOOM });
  collapseSheet();
}

function suggestZoneName(view) {
  const used = new Set([...view.zones.values()].map((entry) => entry.zone.name.toLowerCase()));
  return (
    ZONE_NAME_SUGGESTIONS.find((name) => !used.has(name.toLowerCase())) ?? `Safe zone ${view.zones.size + 1}`
  );
}

function startZoneDraw() {
  const view = selectedView();
  if (!view) return;
  if (state.mode === "history") setMode("live", { focus: false });
  setFollow(false);
  zoneEditor.open({
    mode: "create",
    deviceId: view.device.id,
    deviceName: view.device.name,
    color: view.color,
    suggestedName: suggestZoneName(view),
  });
  collapseSheet();
}

function editZone(view, zoneId) {
  const entry = view.zones.get(zoneId);
  if (!entry) return;
  if (state.mode === "history") setMode("live", { focus: false });
  setFollow(false);
  zoneEditor.open({
    mode: "edit",
    deviceId: view.device.id,
    deviceName: view.device.name,
    color: view.color,
    zone: entry.zone,
  });
  collapseSheet();
}

/** Persist the editor's zone; errors propagate to the editor card. */
async function saveZone({ mode, deviceId, zoneId, payload }) {
  if (mode === "create") {
    const zone = await api.createZone(deviceId, payload);
    onSafeZoneCreated(zone);
    showToast(`Safe zone "${zone?.name ?? payload.name}" created.`, { tone: "success" });
  } else {
    const zone = await api.patchZone(deviceId, zoneId, payload);
    onSafeZoneUpdated(zone);
    showToast(`Safe zone "${zone?.name ?? payload.name ?? "zone"}" updated.`, { tone: "success" });
  }
}

/** Dim the zone being edited and refresh the list while the editor is open. */
function onZoneEditorChange(session, closed) {
  const target = session ?? closed;
  ui.mapArea.toggleAttribute("data-drawing", Boolean(session));
  ui.addZone.disabled = Boolean(session);
  const view = target ? state.views.get(target.deviceId) : null;
  if (view && target.zoneId) styleZone(view, target.zoneId);
  if (view) renderZoneRows(view);
}

async function toggleZone(view, zoneId) {
  const entry = view.zones.get(zoneId);
  if (!entry || state.zoneBusy.has(zoneId)) return;
  const deviceId = view.device.id;
  const active = zoneActive(entry.zone);
  state.zoneBusy.add(zoneId);
  renderZoneRows(view);
  try {
    const zone = await api.patchZone(deviceId, zoneId, { active: !active });
    onSafeZoneUpdated(zone);
    showToast(`${entry.zone.name} ${active ? "paused" : "resumed"}.`);
  } catch (error) {
    showToast(`Could not ${active ? "pause" : "resume"} ${entry.zone.name}: ${error.message}`, { tone: "danger" });
  } finally {
    state.zoneBusy.delete(zoneId);
    const current = state.views.get(deviceId);
    if (current) renderZoneRows(current);
  }
}

async function deleteZone(view, zoneId) {
  const entry = view.zones.get(zoneId);
  if (!entry || state.zoneBusy.has(zoneId)) return;
  const deviceId = view.device.id;
  const name = entry.zone.name;
  const confirmed = await confirmAction({
    title: `Delete "${name}"?`,
    message: `${view.device.name} will no longer be monitored in this safe zone. This cannot be undone.`,
    confirmLabel: "Delete zone",
  });
  if (!confirmed) return;
  state.zoneBusy.add(zoneId);
  renderZoneRows(state.views.get(deviceId));
  try {
    await api.deleteZone(deviceId, zoneId);
    onSafeZoneDeleted(deviceId, zoneId);
    showToast(`Safe zone "${name}" deleted.`);
  } catch (error) {
    showToast(`Could not delete ${name}: ${error.message}`, { tone: "danger" });
  } finally {
    state.zoneBusy.delete(zoneId);
    const current = state.views.get(deviceId);
    if (current) renderZoneRows(current);
  }
}

ui.addZone.addEventListener("click", startZoneDraw);

// Device management ----------------------------------------------------------------------------

function setFormError(message) {
  ui.deviceFormError.textContent = message ?? "";
  ui.deviceFormError.hidden = !message;
}

function setInvalid(input, invalid) {
  if (invalid) input.setAttribute("aria-invalid", "true");
  else input.removeAttribute("aria-invalid");
}

function openDeviceDialog() {
  ui.deviceForm.reset();
  setFormError(null);
  ui.deviceName.removeAttribute("aria-invalid");
  ui.deviceHardware.removeAttribute("aria-invalid");
  ui.deviceSubmit.disabled = false;
  ui.deviceSubmit.textContent = "Create device";
  ui.deviceDialog.showModal();
  ui.deviceName.focus();
}

ui.addDevice.addEventListener("click", openDeviceDialog);
ui.generateHardware.addEventListener("click", () => {
  ui.deviceHardware.value = `collar-${randomHex(3)}`;
  ui.deviceHardware.removeAttribute("aria-invalid");
});

ui.deviceForm.addEventListener("submit", async (event) => {
  event.preventDefault();
  const name = ui.deviceName.value.trim();
  const hardwareId = ui.deviceHardware.value.trim();
  setInvalid(ui.deviceName, !name);
  setInvalid(ui.deviceHardware, !hardwareId);
  if (!name || !hardwareId) {
    setFormError(!name ? "Enter the pet's name." : "Enter a hardware ID, or generate one.");
    (!name ? ui.deviceName : ui.deviceHardware).focus();
    return;
  }
  setFormError(null);
  ui.deviceSubmit.disabled = true;
  ui.deviceSubmit.textContent = "Creating...";
  try {
    const created = await api.createDevice(name, hardwareId);
    const token = created?.device_token;
    const device = sanitizeDevice(created ?? {});
    ui.deviceDialog.close();
    if (device.id) {
      onDeviceCreated(device);
      if (state.mode === "history") setMode("live", { focus: false });
      selectDevice(device.id, { focus: true });
    }
    showTokenDialog({
      title: "Device created",
      lead: `${name} is registered. Provision the collar with this token, or run the simulator with it.`,
      deviceId: device.id,
      token,
    });
  } catch (error) {
    if (error.status === 409) {
      ui.deviceHardware.setAttribute("aria-invalid", "true");
      setFormError(error.message || "This hardware ID is already registered.");
      ui.deviceHardware.focus();
    } else {
      setFormError(error.status === 400 ? error.message : `Could not create the device: ${error.message}`);
    }
  } finally {
    ui.deviceSubmit.disabled = false;
    ui.deviceSubmit.textContent = "Create device";
  }
});

/** Quote a shell argument unless it is plainly safe. */
function shellArg(value) {
  const text = String(value ?? "");
  return /^[A-Za-z0-9._:/=@+-]+$/.test(text) ? text : `'${text.replace(/'/g, "'\\''")}'`;
}

/**
 * The simulator drives an existing device as its owner, so it needs a session
 * of that owner. Never echo a session token: the shell expands the variable.
 */
function simulatorCommand(deviceId, token) {
  const parts = [
    "python3 scripts/simulate_collar.py",
    `--device-id ${shellArg(deviceId)}`,
    `--device-token ${shellArg(token)}`,
    '--session-token "$INTERNET_OF_DOGS_SESSION"',
    "--interval 1",
  ];
  if (location.origin !== DEFAULT_SIMULATOR_ORIGIN) parts.push(`--base-url ${shellArg(location.origin)}`);
  return parts.join(" ");
}

/** How to set INTERNET_OF_DOGS_SESSION: a demo login for demo accounts, else the browser's cookie. */
function simulatorNote() {
  const email = state.owner?.email;
  if (state.demoMode && isDemoEmail(email)) {
    const login = [
      "curl -s -X POST -H 'Content-Type: application/json'",
      `-d ${shellArg(JSON.stringify({ email }))}`,
      shellArg(`${location.origin}/api/v1/auth/demo-login`),
      `| python3 -c 'import json,sys; print(json.load(sys.stdin)["session_token"])'`,
    ].join(" ");
    return `Set INTERNET_OF_DOGS_SESSION to a session of this demo account first: export INTERNET_OF_DOGS_SESSION="$(${login})"`;
  }
  return (
    "Set INTERNET_OF_DOGS_SESSION to your session token first: copy the value of this site's pt_session cookie " +
    "(browser developer tools, Application > Cookies), then run read -s INTERNET_OF_DOGS_SESSION; export INTERNET_OF_DOGS_SESSION. " +
    "It signs in as you: never share it."
  );
}

function resetCopyButton(button, label) {
  button.replaceChildren(icon("copy"), label);
  button.classList.remove("is-copied");
}

function showTokenDialog({ title, lead, deviceId, token }) {
  ui.tokenTitle.textContent = title;
  ui.tokenLead.textContent = lead;
  const hasToken = typeof token === "string" && token.length > 0;
  ui.tokenValue.value = hasToken ? token : "The server did not return a token.";
  ui.tokenCommand.textContent = hasToken ? simulatorCommand(deviceId, token) : "";
  const note = hasToken ? simulatorNote() : null;
  ui.tokenCommandNote.textContent = note ?? "";
  ui.tokenCommandNote.hidden = !note;
  ui.tokenCopy.disabled = !hasToken;
  ui.tokenCommandCopy.disabled = !hasToken;
  resetCopyButton(ui.tokenCopy, "Copy token");
  resetCopyButton(ui.tokenCommandCopy, "Copy command");
  ui.tokenDialog.showModal();
  if (hasToken) ui.tokenCopy.focus();
}

async function copyWithFeedback(button, text, label, fallbackTarget) {
  const copied = await copyText(text);
  if (copied) {
    button.replaceChildren(icon("check"), "Copied");
    button.classList.add("is-copied");
    setTimeout(() => resetCopyButton(button, label), 2000);
  } else {
    // Let the user copy manually.
    if (fallbackTarget instanceof HTMLInputElement) fallbackTarget.select();
    else window.getSelection()?.selectAllChildren(fallbackTarget);
    showToast("Copy is blocked here: the text is selected, press Ctrl+C / Cmd+C.", { tone: "warning" });
  }
}

ui.tokenCopy.addEventListener("click", () =>
  copyWithFeedback(ui.tokenCopy, ui.tokenValue.value, "Copy token", ui.tokenValue),
);
ui.tokenCommandCopy.addEventListener("click", () =>
  copyWithFeedback(ui.tokenCommandCopy, ui.tokenCommand.textContent, "Copy command", ui.tokenCommand),
);
// Do not keep the secret in the DOM once the dialog is dismissed.
ui.tokenDialog.addEventListener("close", () => {
  ui.tokenValue.value = "";
  ui.tokenCommand.textContent = "";
});

ui.rotateToken.addEventListener("click", async () => {
  const view = selectedView();
  if (!view) return;
  const deviceId = view.device.id;
  const name = view.device.name;
  const confirmed = await confirmAction({
    title: `Rotate the token for ${name}?`,
    message: "The current token stops working immediately. The collar must be re-provisioned with the new token.",
    confirmLabel: "Rotate token",
    tone: "primary",
  });
  if (!confirmed) return;
  ui.rotateToken.disabled = true;
  try {
    const result = await api.rotateToken(deviceId);
    const current = state.views.get(deviceId);
    if (current) {
      current.device = { ...current.device, has_token: true };
      if (deviceId === state.selectedId) renderInspectorMeta(current);
    }
    showTokenDialog({
      title: "New device token",
      lead: `The previous token for ${name} no longer works.`,
      deviceId: result?.device_id ?? deviceId,
      token: result?.device_token,
    });
  } catch (error) {
    showToast(`Could not rotate the token: ${error.message}`, { tone: "danger" });
  } finally {
    ui.rotateToken.disabled = false;
  }
});

ui.deleteDevice.addEventListener("click", async () => {
  const view = selectedView();
  if (!view) return;
  const deviceId = view.device.id;
  const name = view.device.name;
  const confirmed = await confirmAction({
    title: `Delete ${name}?`,
    message: `This removes ${name} with its safe zones, location history and alerts, and its token stops working. This cannot be undone.`,
    confirmLabel: "Delete device",
  });
  if (!confirmed) return;
  ui.deleteDevice.disabled = true;
  try {
    await api.deleteDevice(deviceId);
    onDeviceDeleted(deviceId);
    showToast(`${name} deleted.`);
  } catch (error) {
    if (error.status === 404) onDeviceDeleted(deviceId);
    else showToast(`Could not delete ${name}: ${error.message}`, { tone: "danger" });
  } finally {
    ui.deleteDevice.disabled = false;
  }
});

// Dialogs -------------------------------------------------------------------------------------------

/** Accessible confirmation dialog. Resolves true when confirmed. */
function confirmAction({ title, message, confirmLabel, tone = "danger" }) {
  const dialog = ui.confirmDialog;
  if (dialog.open) return Promise.resolve(false);
  ui.confirmTitle.textContent = title;
  ui.confirmMessage.textContent = message;
  ui.confirmOk.textContent = confirmLabel;
  ui.confirmOk.className = `btn btn--${tone}`;
  dialog.returnValue = "";
  return new Promise((resolve) => {
    dialog.addEventListener("close", () => resolve(dialog.returnValue === "confirm"), { once: true });
    dialog.showModal();
    ui.confirmCancel.focus();
  });
}

ui.confirmOk.addEventListener("click", () => ui.confirmDialog.close("confirm"));
ui.confirmCancel.addEventListener("click", () => ui.confirmDialog.close("cancel"));

for (const button of document.querySelectorAll("[data-close]")) {
  button.addEventListener("click", () => button.closest("dialog")?.close());
}
// A click on the backdrop closes dialogs, except the one-time token dialog,
// which must be dismissed explicitly so the token is not lost by accident.
for (const dialog of [ui.deviceDialog, ui.confirmDialog]) {
  dialog.addEventListener("click", (event) => {
    if (event.target === dialog) dialog.close();
  });
}

// Alerts ---------------------------------------------------------------------------------------------

function alertKind(alert) {
  return (
    ALERT_KINDS[alert.alert_type] ?? {
      label: String(alert.alert_type ?? "Alert").replace(/_/g, " "),
      tone: "neutral",
      icon: "info",
      color: "#475569",
    }
  );
}

function insertAlert(alert, { fresh }) {
  if (!alert || typeof alert.id !== "string" || state.alertIds.has(alert.id)) return false;
  state.alertIds.add(alert.id);
  if (fresh) state.freshAlertIds.add(alert.id);
  state.alerts.push(alert);
  return true;
}

/** Merge an updated alert (e.g. acknowledged) into the list. */
function updateAlert(alert) {
  if (!alert || typeof alert.id !== "string") return false;
  const index = state.alerts.findIndex((existing) => existing.id === alert.id);
  if (index === -1) return false;
  state.alerts[index] = { ...state.alerts[index], ...alert };
  return true;
}

function renderAlerts() {
  state.alerts.sort(
    (a, b) =>
      fmt.timeOf(b.recorded_at) - fmt.timeOf(a.recorded_at) || fmt.timeOf(b.created_at) - fmt.timeOf(a.created_at),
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
  renderUnread();
}

function renderUnread() {
  const unread = state.alerts.filter((alert) => !alert.acknowledged_at).length;
  const label = unread > 99 ? "99+" : String(unread);
  ui.alertsUnread.textContent = label;
  ui.alertsUnread.hidden = unread === 0;
  ui.alertsUnread.setAttribute("aria-label", `${unread} unacknowledged`);
  ui.ackAll.hidden = unread < 2;
  ui.sheetBadge.textContent = label;
  ui.sheetBadge.hidden = unread === 0;
  document.title = unread > 0 ? `(${label}) ${APP_TITLE}` : APP_TITLE;
}

function alertItem(alert) {
  const kind = alertKind(alert);
  const acknowledged = Boolean(alert.acknowledged_at);
  const device = state.views.get(alert.device_id)?.device;
  const classes = ["alert", `alert--${kind.tone}`];
  if (acknowledged) classes.push("alert--acked");
  if (state.freshAlertIds.has(alert.id)) classes.push("alert--fresh");

  const meta = [fmt.formatTime(alert.recorded_at)];
  if (device) meta.push(device.hardware_id);
  if (acknowledged) meta.push("Acknowledged");

  const main = h(
    "button",
    {
      type: "button",
      className: "alert__main",
      title: hasLocation(alert) ? "Show on the map" : "Show the device",
      onclick: () => focusAlert(alert),
    },
    h("span", { className: "alert__icon" }, icon(kind.icon, { size: 16 })),
    h(
      "span",
      { className: "alert__content" },
      h(
        "span",
        { className: "alert__title" },
        h("span", {}, kind.label),
        device ? h("span", { className: "alert__device" }, device.name) : null,
      ),
      h("span", { className: "alert__message" }, alert.message),
      h("span", { className: "alert__meta" }, meta.join(" · ")),
    ),
  );
  const ack = acknowledged
    ? null
    : h(
        "button",
        {
          type: "button",
          className: "alert__ack",
          title: "Acknowledge",
          "aria-label": `Acknowledge: ${kind.label}${device ? ` for ${device.name}` : ""}`,
          disabled: state.ackPending.has(alert.id),
          onclick: () => acknowledge(alert),
        },
        icon("check", { size: 15 }),
      );
  return h("li", { className: classes.join(" ") }, main, ack);
}

async function acknowledge(alert, { quiet = false } = {}) {
  if (state.ackPending.has(alert.id)) return;
  state.ackPending.add(alert.id);
  if (!quiet) renderAlerts();
  try {
    const updated = await api.ackAlert(alert.device_id, alert.id);
    updateAlert(updated ?? { ...alert, acknowledged_at: new Date().toISOString() });
  } catch (error) {
    if (quiet) throw error;
    showToast(`Could not acknowledge the alert: ${error.message}`, { tone: "danger" });
  } finally {
    state.ackPending.delete(alert.id);
    if (!quiet) renderAlerts();
  }
}

async function acknowledgeAll() {
  const pending = state.alerts.filter((alert) => !alert.acknowledged_at && !state.ackPending.has(alert.id));
  if (pending.length === 0) return;
  ui.ackAll.disabled = true;
  let failed = 0;
  for (let i = 0; i < pending.length; i += ACK_CONCURRENCY) {
    const batch = pending.slice(i, i + ACK_CONCURRENCY);
    await Promise.all(batch.map((alert) => acknowledge(alert, { quiet: true }).catch(() => failed++)));
  }
  ui.ackAll.disabled = false;
  renderAlerts();
  if (failed > 0) showToast(`${failed} alert(s) could not be acknowledged.`, { tone: "warning" });
}

ui.ackAll.addEventListener("click", acknowledgeAll);

/** Temporary pulsing ring that marks an alert's position. */
function pulseAt(latlng, color) {
  const ring = L.circleMarker(latlng, {
    pane: "playback",
    radius: 16,
    className: "alert-pulse",
    color,
    weight: 3,
    fill: false,
    interactive: false,
  }).addTo(map);
  setTimeout(() => ring.remove(), 3200);
}

function focusAlert(alert) {
  const view = state.views.get(alert.device_id);
  if (view && state.mode === "live" && alert.device_id !== state.selectedId) {
    selectDevice(alert.device_id, { focus: false });
  }
  setFollow(false);
  if (hasLocation(alert)) {
    const latlng = [alert.latitude, alert.longitude];
    map.flyTo(latlng, Math.max(map.getZoom(), ALERT_ZOOM), { duration: 0.8 });
    pulseAt(latlng, alertKind(alert).color);
  } else if (view) {
    focusView(view);
  }
  collapseSheet();
}

/** Toast, sound and desktop notification for an alert that just happened. */
function announceAlert(alert) {
  const kind = alertKind(alert);
  const name = state.views.get(alert.device_id)?.device.name ?? "Your pet";
  showToast(`${kind.label} · ${name}: ${alert.message}`, {
    tone: kind.tone,
    action: { label: "Show", onClick: () => focusAlert(alert) },
  });
  if (NOTIFY_ALERT_TYPES.has(alert.alert_type)) {
    notifications.alert({
      title: `${kind.label}: ${name}`,
      body: String(alert.message ?? ""),
      tag: alert.id,
      onClick: () => focusAlert(alert),
    });
  }
}

function removeAlertsFor(deviceId) {
  state.alerts = state.alerts.filter((alert) => {
    if (alert.device_id !== deviceId) return true;
    state.alertIds.delete(alert.id);
    return false;
  });
}

// Notifications toggle ---------------------------------------------------------------------------------

function renderNotifyToggle() {
  const on = notifications.enabled;
  const blocked = notifications.permission() === "denied";
  ui.notifyToggle.replaceChildren(icon(on ? "bell" : "bellOff", { size: 18 }));
  ui.notifyToggle.setAttribute("aria-pressed", String(on));
  ui.notifyToggle.classList.toggle("is-on", on);
  const label = on
    ? blocked
      ? "Alert sound on (desktop notifications are blocked by the browser)"
      : "Alert notifications on"
    : "Turn on alert notifications";
  ui.notifyToggle.title = label;
  ui.notifyToggle.setAttribute("aria-label", label);
}

ui.notifyToggle.addEventListener("click", async () => {
  if (notifications.enabled) {
    notifications.disable();
    renderNotifyToggle();
    showToast("Alert notifications off.");
    return;
  }
  const permission = await notifications.enable();
  renderNotifyToggle();
  notifications.chime();
  if (permission === "granted") {
    showToast("Notifications on: you will be alerted when a pet leaves a safe zone or its battery is critical.", {
      tone: "success",
    });
  } else if (permission === "unsupported") {
    showToast("This browser has no desktop notifications; alerts will play a sound instead.", { tone: "warning" });
  } else {
    showToast("Desktop notifications are not allowed; alerts will play a sound instead.", { tone: "warning" });
  }
});

// Browsers only start audio after a user gesture; resume it on the first one
// when notifications were left on in a previous session.
if (notifications.enabled) {
  window.addEventListener("pointerdown", () => notifications.unlockAudio(), { once: true, capture: true });
}

// REST snapshot -------------------------------------------------------------------------------------------

async function loadDeviceDetails(device) {
  const id = device.id;
  try {
    const [zones, latest, alerts] = await Promise.all([
      api.listZones(id),
      api.latest(id).catch((error) => (error.status === 404 ? null : Promise.reject(error))),
      api.alerts(id, ALERTS_PER_DEVICE),
    ]);
    let points = [];
    if (latest?.telemetry) {
      // History is returned oldest first, so ask for a window that ends at
      // the latest fix to get the most recent part of the route.
      const from = new Date(fmt.timeOf(latest.telemetry.recorded_at) - LIVE_TRAIL_WINDOW_MS).toISOString();
      points = (await api.history(id, { from, limit: LIVE_TRAIL_LIMIT }))?.points ?? [];
    }
    return {
      device,
      zones: zones?.safe_zones ?? [],
      latest: latest?.telemetry ?? null,
      points,
      alerts: alerts?.alerts ?? [],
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
  if (!state.owner) return;
  const generation = ++state.snapshotGeneration;
  state.loading = true;
  state.buffered = [];
  try {
    const [deviceList, communityPets] = await Promise.all([
      api.listDevices(),
      // The community map is optional: the owner's own data still loads if it fails.
      api.listCommunityPets({ limit: COMMUNITY_LIMIT }).catch((error) => {
        if (error.status === 401) throw error;
        showToast(`Could not load community pets: ${error.message}`, { tone: "warning" });
        return null;
      }),
    ]);
    const devices = deviceList?.devices ?? [];
    const loaded = await Promise.all(devices.map(loadDeviceDetails));
    if (generation !== state.snapshotGeneration) return;

    for (const view of [...state.views.values()]) removeView(view);
    state.alerts = [];
    state.alertIds.clear();
    state.nextColor = 0;
    state.zoneRows.clear();
    state.zoneRowsDeviceId = null;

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
    if (communityPets) community.replaceAll(communityPets.pets ?? []);

    const buffered = state.buffered;
    state.buffered = [];
    state.loading = false;
    for (const message of buffered) applyEvent(message);

    state.snapshotLoaded = true;
    reconcileAfterSnapshot();
    renderDeviceList();
    renderAlerts();
    ensureSelection();
    renderLiveChip();
    if (!state.viewInitialized && state.mode === "live") fitInitialView();
  } catch (error) {
    if (generation !== state.snapshotGeneration) return;
    // An expired session is handled by the 401 hook (back to the sign-in screen).
    if (error.status === 401) return;
    showToast(`Could not load devices (${error.message}). Retrying...`, { tone: "danger" });
    setTimeout(() => {
      if (generation === state.snapshotGeneration && socket.current?.readyState === WebSocket.OPEN) {
        loadSnapshot();
      }
    }, SNAPSHOT_RETRY_MS);
  }
}

/**
 * First view after sign-in: your own pets (and the community pets near them)
 * when they have fixes, else the community pets, else your safe zones.
 */
function fitInitialView() {
  const own = [...state.views.values()]
    .filter((view) => view.latest)
    .map((view) => L.latLng(view.latest.latitude, view.latest.longitude));
  const others = community.latLngs();
  if (own.length === 0 && others.length === 0) {
    focusView(selectedView());
    return;
  }
  const bounds = L.latLngBounds(own.length > 0 ? own : others);
  if (own.length > 0) {
    const center = bounds.getCenter();
    for (const latlng of others) if (center.distanceTo(latlng) <= NEARBY_COMMUNITY_M) bounds.extend(latlng);
  }
  const single = bounds.getNorthEast().equals(bounds.getSouthWest());
  if (single) map.setView(bounds.getCenter(), own.length > 0 ? FIX_ZOOM : OVERVIEW_ZOOM);
  else map.fitBounds(bounds, { padding: [56, 56], maxZoom: FIX_ZOOM });
  state.viewInitialized = true;
}

/** Close overlays that refer to devices or zones that no longer exist. */
function reconcileAfterSnapshot() {
  if (zoneEditor.isActive()) {
    const view = state.views.get(zoneEditor.deviceId);
    if (!view || (zoneEditor.zoneId && !view.zones.has(zoneEditor.zoneId))) zoneEditor.close();
    else if (zoneEditor.zoneId) styleZone(view, zoneEditor.zoneId);
  }
  if (state.mode === "history" && !state.views.has(historyExplorer.deviceId)) {
    setMode("live", { focus: false });
  }
}

// Live events ------------------------------------------------------------------------------------------------

function applyEvent(message) {
  switch (message.type) {
    case "device_created":
      return onDeviceCreated(message.device);
    case "device_deleted":
      return onDeviceDeleted(message.device_id);
    case "config_updated":
      return applyConfig(message.config);
    case "safe_zone_created":
      return onSafeZoneCreated(message.safe_zone);
    case "safe_zone_updated":
      return onSafeZoneUpdated(message.safe_zone);
    case "safe_zone_deleted":
      return onSafeZoneDeleted(message.device_id, message.safe_zone_id);
    case "telemetry":
      return onTelemetry(message);
    case "alert_acknowledged":
      return onAlertAcknowledged(message.alert);
    case "device_updated":
      return onDeviceUpdated(message.device);
    case "community_pet_updated":
      return onCommunityPetUpdated(message.pet);
    case "community_pet_removed":
      return community.remove(message.pet_id);
    default:
      return undefined;
  }
}

/** Sharing settings or the lost report changed (here or in another tab): `device_updated`. */
function onDeviceUpdated(device) {
  if (!device || typeof device.id !== "string") return;
  const view = state.views.get(device.id);
  if (!view) return;
  const { config, ...rest } = sanitizeDevice(device);
  view.device = { ...view.device, ...rest };
  if (view.device.id === state.selectedId) ui.inspectorName.textContent = view.device.name;
  renderLostChange(view.device.id);
  // Configuration changes are versioned; never roll back to an older one.
  if (config) applyConfig(withDeviceId(config, device.id));
}

function onCommunityPetUpdated(pet) {
  const result = community.upsert(pet);
  if (!result) return;
  if (pet.is_lost === true && result.previous?.is_lost !== true) announceLostPet(pet);
  // Opened before any pet had a fix: show the first community pet that moves.
  if (state.snapshotLoaded && !state.viewInitialized && state.mode === "live") {
    map.setView([pet.latitude, pet.longitude], OVERVIEW_ZOOM);
    state.viewInitialized = true;
  }
}

function announceLostPet(pet) {
  const show = () => community.focus(pet.pet_id);
  // Owners without a community handle are shown by pet name only.
  const handle = ownerHandle(pet);
  showToast(handle ? `Lost pet alert: ${pet.name} (${handle})` : `Lost pet alert: ${pet.name}`, {
    tone: "live",
    action: { label: "Show", onClick: show },
  });
  notifications.alert({
    title: `Lost pet nearby: ${pet.name}`,
    body: handle ? `Owned by ${handle}. Its exact location is on the map.` : "Its exact location is on the map.",
    tag: `lost-${pet.pet_id}`,
    onClick: show,
  });
}

function onDeviceCreated(device) {
  if (!device || typeof device.id !== "string" || state.views.has(device.id)) return;
  const view = createView(device);
  addView(view, { prepend: true });
  renderCard(view);
  renderDeviceList();
  ensureSelection();
  renderLiveChip();
}

function onDeviceDeleted(deviceId) {
  const view = state.views.get(deviceId);
  if (!view) return;
  if (zoneEditor.deviceId === deviceId) zoneEditor.close();
  if (state.mode === "history" && historyExplorer.deviceId === deviceId) setMode("live", { focus: false });
  removeView(view);
  removeAlertsFor(deviceId);
  renderDeviceList();
  renderAlerts();
  ensureSelection();
  renderLiveChip();
}

function onSafeZoneCreated(zone) {
  const view = zone ? state.views.get(zone.device_id) : null;
  if (!view || !addZone(view, zone)) return;
  renderCard(view);
  renderZoneRows(view);
  // Opened before the simulator ran: show the new zone straight away.
  if (!state.viewInitialized) {
    map.fitBounds(view.zones.get(zone.id).layer.getBounds(), { padding: [40, 40], maxZoom: FIX_ZOOM });
    state.viewInitialized = true;
  }
}

function onSafeZoneUpdated(zone) {
  const view = zone ? state.views.get(zone.device_id) : null;
  if (!view) return;
  updateZone(view, zone);
  renderCard(view);
  renderZoneRows(view);
}

function onSafeZoneDeleted(deviceId, zoneId) {
  const view = state.views.get(deviceId);
  if (!view) return;
  if (zoneEditor.isEditing(deviceId, zoneId)) {
    zoneEditor.close();
    showToast("The safe zone you were editing was deleted.", { tone: "warning" });
  }
  if (!removeZone(view, zoneId)) return;
  renderCard(view);
  renderZoneRows(view);
}

function onAlertAcknowledged(alert) {
  if (updateAlert(alert)) renderAlerts();
}

let resyncTimer = null;

function onTelemetry(message) {
  const point = message.telemetry;
  if (!point) return;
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
      (message.geofence_status ?? [])
        .filter((status) => {
          const entry = view.zones.get(status.safe_zone_id);
          return entry && zoneActive(entry.zone);
        })
        .map((status) => [status.safe_zone_id, { inside: status.inside, distance_m: status.distance_m }]),
    );
    setLatest(view, point);
    const latlng = [point.latitude, point.longitude];
    if (state.mode === "live") {
      if (!state.viewInitialized) {
        map.setView(latlng, FIX_ZOOM);
        state.viewInitialized = true;
      } else if (state.follow && state.selectedId === view.device.id && !zoneEditor.isActive()) {
        map.panTo(latlng, { animate: true, duration: 0.5 });
      }
    }
  }

  const triggered = (message.alerts_triggered ?? []).filter((alert) => insertAlert(alert, { fresh: true }));
  if (triggered.length > 0) {
    renderAlerts();
    for (const alert of triggered) announceAlert(alert);
  }
}

// WebSocket ----------------------------------------------------------------------------------------------------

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
  if (socket.current || !state.owner) return;
  if (!navigator.onLine) {
    setConnection("disconnected", "Offline", "The browser is offline");
    return;
  }
  const scheme = location.protocol === "https:" ? "wss:" : "ws:";
  const ws = new WebSocket(`${scheme}//${location.host}/api/v1/ws`);
  socket.current = ws;
  if (socket.everConnected) setConnection("reconnecting", "Reconnecting...");
  let opened = false;

  ws.addEventListener("open", () => {
    if (socket.current !== ws) return;
    opened = true;
    socket.delay = RECONNECT_MIN_MS;
    socket.lastMessageAt = Date.now();
    socket.everConnected = true;
    setConnection("connected", "Live");
  });
  ws.addEventListener("message", (event) => {
    // Frames of a socket that was replaced or closed (sign-out, user switch)
    // belong to a previous session.
    if (socket.current !== ws) return;
    socket.lastMessageAt = Date.now();
    handleFrame(event.data);
  });
  ws.addEventListener("close", () => {
    if (socket.current !== ws) return;
    socket.current = null;
    scheduleReconnect();
    // Browsers hide the handshake status. A socket that never opened may have
    // been refused with 401, so check the session instead of retrying forever;
    // the 401 hook returns to the sign-in screen and cancels the retry.
    if (!opened && state.owner) verifySession();
  });
}

function scheduleReconnect() {
  clearTimeout(socket.timer);
  if (!state.owner) return;
  if (!navigator.onLine) {
    setConnection("disconnected", "Offline", "The browser is offline");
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
  setConnection("disconnected", "Offline", "The browser is offline");
});
window.addEventListener("online", () => {
  socket.delay = RECONNECT_MIN_MS;
  if (state.owner) connect();
  else if (!auth.isShown()) boot();
});

/** Close the socket for good and cancel any pending reconnect. */
function closeSocket() {
  clearTimeout(socket.timer);
  socket.timer = null;
  dropSocket();
  socket.delay = RECONNECT_MIN_MS;
  socket.everConnected = false;
  socket.lastMessageAt = 0;
}

// Mobile bottom sheet ------------------------------------------------------------------------------------------

function setSheet(open) {
  ui.app.dataset.sheet = open ? "open" : "closed";
  for (const button of [ui.sheetToggle, ui.sheetHandle]) button.setAttribute("aria-expanded", String(open));
  ui.sheetToggle.setAttribute("aria-label", open ? "Show the map" : "Show devices and alerts");
  ui.sheetToggleLabel.textContent = open ? "Map" : "Devices";
  ui.sheetToggle.querySelector(".icon")?.replaceWith(icon(open ? "map" : "menu", { size: 18 }));
  // Off-screen sheet content should not be reachable with Tab on mobile.
  ui.sidebarBody.inert = isCompact() && !open;
  ui.accountBar.inert = isCompact() && !open;
}

function collapseSheet() {
  if (isCompact()) setSheet(false);
}

const toggleSheet = () => setSheet(ui.app.dataset.sheet !== "open");
ui.sheetToggle.addEventListener("click", toggleSheet);
ui.sheetHandle.addEventListener("click", toggleSheet);
ui.sidebarHeader.addEventListener("click", (event) => {
  if (isCompact() && !event.target.closest("button, a, input, label")) toggleSheet();
});
mobileQuery.addEventListener("change", () => setSheet(ui.app.dataset.sheet === "open"));

// Keyboard --------------------------------------------------------------------------------------------------------

document.addEventListener("keydown", (event) => {
  if (event.key !== "Escape" || document.querySelector("dialog[open]") || auth.isShown()) return;
  if (zoneEditor.isActive()) {
    event.preventDefault();
    zoneEditor.close();
  } else if (isCompact() && ui.app.dataset.sheet === "open") {
    setSheet(false);
  }
});

// Toasts -------------------------------------------------------------------------------------------------------------

let toastTimer = null;

/**
 * Show a short message over the map.
 * @param {string} text
 * @param {{tone?: "info"|"success"|"warning"|"danger"|"live", action?: {label: string, onClick: () => void}}} [options]
 */
function showToast(text, { tone = "info", action = null } = {}) {
  const children = [h("span", { className: "toast__text" }, text)];
  if (action) {
    children.push(
      h(
        "button",
        {
          type: "button",
          className: "toast__action",
          onclick: () => {
            ui.toast.hidden = true;
            action.onClick();
          },
        },
        action.label,
      ),
    );
  }
  children.push(
    h(
      "button",
      { type: "button", className: "toast__close", "aria-label": "Dismiss", onclick: () => (ui.toast.hidden = true) },
      icon("x", { size: 14 }),
    ),
  );
  ui.toast.replaceChildren(...children);
  ui.toast.dataset.tone = tone;
  ui.toast.hidden = false;
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => (ui.toast.hidden = true), tone === "info" ? 4500 : 7000);
}

// Account: community handle ------------------------------------------------------------------------------------------
//
// Other users see an owner's pets by name only, plus this optional public
// handle when the owner sets one. The account's display name is never shown
// on the community map.

const MAX_HANDLE_LENGTH = 40;

const currentHandle = () =>
  typeof state.owner?.community_handle === "string" ? state.owner.community_handle : "";

function setHandleError(message) {
  ui.handleError.textContent = message ?? "";
  ui.handleError.hidden = !message;
  if (message) ui.handleInput.setAttribute("aria-invalid", "true");
  else ui.handleInput.removeAttribute("aria-invalid");
}

function updateHandleSave() {
  const unchanged = ui.handleInput.value.trim() === currentHandle();
  ui.handleSave.disabled = state.handleSaving || !state.owner || unchanged;
  ui.handleSave.textContent = state.handleSaving ? "Saving..." : "Save";
}

/** Show the saved handle; `reset` also discards whatever is typed in the field. */
function renderHandle({ reset = false } = {}) {
  const handle = currentHandle();
  ui.handleCurrent.textContent = handle || "Not set";
  ui.handleCurrent.classList.toggle("is-empty", !handle);
  if (reset) {
    ui.handleInput.value = handle;
    setHandleError(null);
  }
  ui.handleInput.disabled = state.handleSaving || !state.owner;
  updateHandleSave();
}

ui.handleInput.addEventListener("input", () => {
  setHandleError(null);
  updateHandleSave();
});

ui.handleDetails.addEventListener("toggle", () => {
  if (ui.handleDetails.open && !state.handleSaving) renderHandle({ reset: true });
});

ui.handleForm.addEventListener("submit", async (event) => {
  event.preventDefault();
  if (!state.owner || state.handleSaving) return;
  const value = ui.handleInput.value.trim();
  if (value === currentHandle()) return;
  if (value.length > MAX_HANDLE_LENGTH) {
    setHandleError(`The handle can have at most ${MAX_HANDLE_LENGTH} characters.`);
    return;
  }
  const generation = state.sessionGeneration;
  const ownerId = state.owner.id;
  state.handleSaving = true;
  setHandleError(null);
  renderHandle();
  try {
    // A blank handle clears it: other users then see only the pets' names.
    const result = await api.patchMe({ community_handle: value || null });
    if (generation !== state.sessionGeneration || state.owner?.id !== ownerId) return;
    const owner = result?.owner;
    state.owner =
      owner && owner.id === ownerId ? owner : { ...state.owner, community_handle: value || null };
    auth.renderAccount(state.owner, { demoMode: state.demoMode });
    const saved = currentHandle();
    ui.handleInput.value = saved;
    showToast(
      saved
        ? `Community handle saved: other users see "${saved}" next to your pets.`
        : "Community handle cleared: other users see only your pets' names.",
      { tone: "success" },
    );
  } catch (error) {
    if (generation !== state.sessionGeneration) return;
    setHandleError(error.message);
    showToast(`Could not save the community handle: ${error.message}`, { tone: "danger" });
  } finally {
    if (generation === state.sessionGeneration) {
      state.handleSaving = false;
      renderHandle();
    }
  }
});

// Session ------------------------------------------------------------------------------------------------------------

/** Show the sign-in screen; the app behind it is inert. */
function showSignIn(message = null) {
  ui.app.inert = true;
  setConnection("disconnected", "Signed out");
  auth.show({ message });
}

/**
 * Start a session for the owner of the current cookie: `GET /auth/me`, then
 * the WebSocket, whose `connected` frame loads the snapshot. Rejects with the
 * ApiError when there is no valid session.
 */
async function startSession() {
  const me = await api.me();
  if (!me?.owner || typeof me.owner.id !== "string") throw new Error("Unexpected /auth/me response");
  state.sessionGeneration++;
  state.owner = me.owner;
  state.demoMode = me.demo_mode === true;
  auth.hide();
  ui.app.inert = false;
  auth.renderAccount(state.owner, { demoMode: state.demoMode });
  ui.handleDetails.open = false;
  renderHandle({ reset: true });
  if (state.demoMode) auth.loadDemoAccounts();
  setConnection("connecting", "Connecting...");
  connect();
}

/**
 * Forget everything about the current owner: close the socket (and cancel
 * reconnects), then clear own devices, trails, zones, alerts, the inspector,
 * history, open dialogs and every community pet.
 */
function endSession() {
  state.owner = null;
  state.demoMode = false;
  state.sessionGeneration++;
  closeSocket();
  clearTimeout(resyncTimer);

  zoneEditor.close();
  if (state.mode === "history") setMode("live", { focus: false });
  for (const dialog of document.querySelectorAll("dialog[open]")) dialog.close();
  map.closePopup();

  state.snapshotGeneration++;
  state.loading = false;
  state.buffered = [];
  state.snapshotLoaded = false;
  state.viewInitialized = false;
  for (const view of [...state.views.values()]) removeView(view);
  state.selectedId = null;
  state.alerts = [];
  state.alertIds.clear();
  state.freshAlertIds.clear();
  state.ackPending.clear();
  state.nextColor = 0;
  state.pendingMode = null;
  state.pendingSharing = null;
  state.pendingLost = null;
  state.handleSaving = false;
  state.intervalsDirty = false;
  state.intervalsSaving = false;
  state.intervalsServerError = null;
  state.zoneBusy.clear();
  state.zoneRows.clear();
  state.zoneRowsDeviceId = null;
  community.clear();

  renderDeviceList();
  renderAlerts();
  renderInspector();
  renderLiveChip();
  ui.handleDetails.open = false;
  renderHandle({ reset: true });
  setConnection("disconnected", "Signed out");
}

async function signOut() {
  if (!state.owner || state.switching) return;
  state.switching = true;
  auth.setAccountBusy(true);
  try {
    await api.logout();
  } catch (error) {
    // 401: the session had already ended. Anything else keeps the session.
    if (error.status !== 401) {
      showToast(`Could not sign out: ${error.message}`, { tone: "danger" });
      return;
    }
  } finally {
    state.switching = false;
    auth.setAccountBusy(false);
  }
  endSession();
  auth.renderAccount(null, { demoMode: false });
  showSignIn();
}

/** Demo mode: sign out and sign in as another `@demo.local` account. */
async function switchUser(email) {
  if (!state.owner || state.switching) return;
  state.switching = true;
  auth.setAccountBusy(true);
  const name = auth.displayNameFor(email);
  endSession();
  setConnection("connecting", `Switching to ${name}...`);
  try {
    await api.logout().catch(() => {});
    await api.demoLogin(email);
    await startSession();
    showToast(`Signed in as ${state.owner.display_name}.`, { tone: "success" });
  } catch (error) {
    auth.renderAccount(null, { demoMode: false });
    showSignIn(`Could not switch to ${name}: ${error.message}`);
  } finally {
    state.switching = false;
    auth.setAccountBusy(false);
  }
}

let sessionCheck = null;

/**
 * Confirm with `GET /auth/me` that the current session is still valid, and
 * go back to the sign-in screen if it is not. A single stray 401 (say, a
 * request of the previous session answered after a user switch) must not
 * end the new session, hence the check.
 */
async function verifySession() {
  if (!state.owner || state.switching || sessionCheck) return;
  const generation = state.sessionGeneration;
  sessionCheck = api.me().then(
    () => false,
    (error) => error.status === 401,
  );
  const expired = await sessionCheck;
  sessionCheck = null;
  if (!expired || generation !== state.sessionGeneration || !state.owner || state.switching) return;
  endSession();
  auth.renderAccount(null, { demoMode: false });
  showSignIn("Your session has ended. Please sign in again.");
}

// A 401 while signed in usually means the session expired or was revoked.
onUnauthorized(() => verifySession());

let bootTimer = null;

/**
 * Why the last Google / Apple sign-in failed (the callback's `?auth_error=`),
 * until it has been shown once.
 */
let pendingAuthError = null;

/** Resume the session of the current cookie, or show the sign-in screen. */
async function boot() {
  clearTimeout(bootTimer);
  // Take `?auth_error=` out of the address bar right away, signed in or not.
  pendingAuthError = consumeAuthError() ?? pendingAuthError;
  if (state.owner) return;
  try {
    await startSession();
    if (pendingAuthError) {
      // A failed attempt to sign in again: the existing session is still valid.
      showToast(`${pendingAuthError} You are still signed in as ${state.owner.display_name}.`, { tone: "warning" });
      pendingAuthError = null;
    }
  } catch (error) {
    if (state.owner) return;
    if (error.status === 401) {
      showSignIn(pendingAuthError);
      pendingAuthError = null;
    } else {
      const unreachable = `Cannot reach the server (${error.message}). Retrying...`;
      showSignIn(pendingAuthError ? `${pendingAuthError} ${unreachable}` : unreachable);
      bootTimer = setTimeout(boot, SESSION_RETRY_MS);
    }
  }
}

// Start ----------------------------------------------------------------------------------------------------------------

// Keep "x s ago" labels and lost report countdowns fresh.
setInterval(() => {
  for (const view of state.views.values()) renderLastFix(view);
  refreshLostStates();
  community.refreshTimes();
}, 5000);

setSheet(false);
renderNotifyToggle();
renderDeviceList();
renderAlerts();
renderInspector();
boot();
