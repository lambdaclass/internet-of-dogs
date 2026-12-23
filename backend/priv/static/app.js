// internet-of-dogs web app: sign-in, My Pets, the pet detail sheet, the live
// map with safe zones and history playback, community pets and alerts.
//
// Plain browser ES modules with no build step, served by the backend at `/app`
// and `/static/*`. The page starts with `GET /api/v1/auth/me`: a visitor
// without a session gets the public Community Lost & Found (lost-found.js),
// with a Sign in button, and nothing else of the app. Once signed in, data
// comes from the REST API on every (re)connect and is then kept up to date
// by the `/api/v1/ws` WebSocket.
//
// The API talks about devices; owners see pets. A pet is one device (its
// collar) with everything shown about it, kept here as a `DeviceView`.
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
import { consumeIntent, createLostFound } from "./lost-found.js";
import { createNearby } from "./nearby.js";
import { notifications } from "./notify.js";
import {
  LIVE_INTERVAL,
  RING_COOLDOWN_S,
  RING_QUEUED_TEXT,
  SAVING_INTERVAL,
  batteryStatus,
  byNewest,
  connectionStatus,
  formatRemaining,
  intervalsPatch,
  isActivelyLost,
  lastSeenLabel,
  lostState,
  powerStatus,
  proximityStatus,
  ringReadyAt,
  zoneSummary,
} from "./pet-status.js";
import { createMapCard, createPetsView, createSheetSummary } from "./pets-view.js";
import * as poly from "./polygon.js";
import { createZoneEditor } from "./zone-editor.js";

const OSM_TILES = "https://tile.openstreetmap.org/{z}/{x}/{y}.png";
// Static, trusted markup required by the OpenStreetMap tile usage policy.
const OSM_ATTRIBUTION =
  '&copy; <a href="https://www.openstreetmap.org/copyright">OpenStreetMap</a> contributors';

/**
 * Whether owners can manage safe zones here: the pet detail sheet's Safe Zones
 * card and the zone editor. Turned off for now; set to true to bring both back.
 * Zones that already exist are still loaded, monitored and drawn on the map.
 */
const SAFE_ZONES_UI_ENABLED = false;

const APP_NAME = "Internet of Dogs";
const VIEW_LABELS = { pets: "My Pets", map: "Map", community: "Lost & Found", alerts: "Alerts" };
/** What a visitor was about to do when they chose to sign in; Google and Apple leave the page. */
const AFTER_SIGN_IN_KEY = "internet-of-dogs:after-sign-in";
/** Which view opens first on this browser: "pets" (default) or "map". */
const START_SCREEN_KEY = "internet-of-dogs:start-screen";
const START_SCREENS = ["pets", "map"];
const LIVE_TRAIL_WINDOW_MS = 6 * 60 * 60 * 1000;
const LIVE_TRAIL_LIMIT = 5000;
const ALERTS_PER_DEVICE = 50;
const MAX_ALERTS = 100;
const MAX_TRAIL_POINTS = 5000;
const FIX_ZOOM = 17;
const PET_ZOOM = 16;
const ALERT_ZOOM = 16;
const RECONNECT_MIN_MS = 500;
const RECONNECT_MAX_MS = 10_000;
const PING_INTERVAL_MS = 25_000;
const STALE_SOCKET_MS = 60_000;
const SNAPSHOT_RETRY_MS = 3_000;
const RING_TICK_MS = 250;
const ACK_CONCURRENCY = 6;
const DEFAULT_SIMULATOR_ORIGIN = "http://localhost:8080";
const SESSION_RETRY_MS = 3_000;
const COMMUNITY_LIMIT = 200;
/** Community pets this close to your own pets are included in the first view. */
const NEARBY_COMMUNITY_M = 5_000;
const OVERVIEW_ZOOM = 15;

// Pet colors avoid green and red, which are reserved for zone status.
const DEVICE_COLORS = ["#2563eb", "#9333ea", "#db2777", "#ea580c", "#0891b2", "#4f46e5", "#ca8a04", "#0d9488"];
const ZONE_COLORS = { inside: "#16a34a", outside: "#dc2626", unknown: "#64748b", paused: "#94a3b8" };
/** Halo around your own pets while they are reported lost. */
const LOST_COLOR = "#dc2626";
/** The browser's own position on the map. */
const USER_COLOR = "#0284c7";

const ALERT_KINDS = {
  exited_safe_zone: { label: "Left safe zone", tone: "danger", icon: "shieldX", color: "#dc2626" },
  entered_safe_zone: { label: "Back in safe zone", tone: "success", icon: "shieldCheck", color: "#16a34a" },
  low_battery: { label: "Low battery", tone: "warning", icon: "batteryLow", color: "#d97706" },
  critical_battery: { label: "Critical battery", tone: "danger", icon: "batteryAlert", color: "#dc2626" },
};
/** Fresh alerts of these types trigger a desktop notification and chime. */
const NOTIFY_ALERT_TYPES = new Set(["exited_safe_zone", "critical_battery"]);

const ZONE_NAME_SUGGESTIONS = ["Home Yard", "Park", "Daycare", "Grandma's House", "Beach"];
const SHARING_VALUES = new Set(["community", "lost_only", "private"]);

// DOM ------------------------------------------------------------------------------

const $ = (id) => document.getElementById(id);

const ui = {
  app: $("app"),
  panels: [...document.querySelectorAll("[data-view-panel]")],
  navButtons: [...document.querySelectorAll("[data-nav]")],
  unreadBadges: [...document.querySelectorAll("[data-unread]")],
  connection: $("connection"),
  connectionLabel: $("connection-label"),
  notifyToggle: $("notify-toggle"),
  signIn: $("sign-in"),
  authClose: $("auth-close"),

  accountButton: $("account-button"),
  accountButtonAvatar: $("account-button-avatar"),
  accountPanel: $("account-panel"),
  accountBackdrop: $("account-backdrop"),
  accountClose: $("account-close"),
  accountAvatar: $("account-avatar"),
  startScreenButtons: [...document.querySelectorAll("[data-start-screen]")],
  handleDetails: $("handle-details"),
  handleCurrent: $("handle-current"),
  handleForm: $("handle-form"),
  handleInput: $("handle-input"),
  handleSave: $("handle-save"),
  handleError: $("handle-error"),

  petsTitle: $("pets-title"),
  petsLoading: $("pets-loading"),
  addPet: $("add-pet"),
  viewMap: $("view-map"),
  viewMapBadge: $("view-map-badge"),
  empty: $("empty-state"),
  emptyAddPet: $("empty-add-pet"),
  emptyViewMap: $("empty-view-map"),
  communitySummary: $("community-summary"),
  communityOpen: $("community-open"),
  nearbyBar: $("nearby-bar"),
  nearbyText: $("nearby-text"),
  nearbyEnable: $("nearby-enable"),
  nearbyDisable: $("nearby-disable"),

  sheet: $("pet-sheet"),
  sheetBackdrop: $("pet-sheet-backdrop"),
  sheetBody: $("pet-sheet-body"),
  sheetClose: $("pet-sheet-close"),
  lostControl: $("lost-control"),
  lostTitle: $("lost-title"),
  lostDetail: $("lost-detail"),
  lostReport: $("lost-report"),
  lostFound: $("lost-found"),
  powerSaving: $("power-saving"),
  powerHelp: $("power-help"),
  sharingControl: $("sharing-control"),
  sharingButtons: [...document.querySelectorAll("#sharing-control [data-visibility]")],
  approximateToggle: $("approximate-toggle"),
  sharingHelp: $("sharing-help"),
  intervalsForm: $("intervals-form"),
  intervalInputs: {
    live_interval_s: $("interval-live"),
    eco_interval_s: $("interval-eco"),
  },
  intervalsError: $("intervals-error"),
  intervalsSave: $("intervals-save"),
  intervalsReset: $("intervals-reset"),
  safeZonesSection: $("safe-zones-section"),
  addZone: $("add-zone"),
  zoneCount: $("zone-count"),
  zoneList: $("zone-list"),
  zonesEmpty: $("zones-empty"),
  collarFacts: $("collar-facts"),
  rotateToken: $("rotate-token"),
  removePet: $("remove-pet"),

  alertsTitle: $("alerts-title"),
  alerts: $("alerts"),
  alertsEmpty: $("alerts-empty"),
  alertsUnread: $("alerts-unread"),
  ackAll: $("ack-all"),

  mapArea: $("map-area"),
  mapBack: $("map-back"),
  viewLive: $("view-live"),
  viewHistory: $("view-history"),
  locateMe: $("locate-me"),
  liveChip: $("live-chip"),
  liveChipLabel: $("live-chip-label"),
  liveChipName: $("live-chip-name"),
  mapPetClose: $("map-pet-close"),
  follow: $("follow"),
  historyDevice: $("history-device"),
  historyPet: $("history-pet"),
  toast: $("toast"),

  deviceDialog: $("device-dialog"),
  deviceForm: $("device-form"),
  deviceName: $("device-name"),
  deviceHardware: $("device-hardware"),
  generateHardware: $("generate-hardware"),
  deviceFormError: $("device-form-error"),
  deviceSubmit: $("device-submit"),

  tokenDialog: $("token-dialog"),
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
if (ui.safeZonesSection) ui.safeZonesSection.hidden = !SAFE_ZONES_UI_ENABLED;

const mobileQuery = window.matchMedia("(max-width: 860px)");
const isCompact = () => mobileQuery.matches;

// Map --------------------------------------------------------------------------------

/** A Leaflet map with OpenStreetMap tiles, showing the world. */
function createMap(container) {
  const created = L.map(container, { worldCopyJump: true, zoomControl: false }).setView([20, 0], 2);
  L.tileLayer(OSM_TILES, { maxZoom: 19, attribution: OSM_ATTRIBUTION }).addTo(created);
  L.control.zoom({ position: "bottomright" }).addTo(created);
  return created;
}

// The map starts hidden (My Pets opens first), so it has no size and loads no
// tiles until `showView("map")`. Camera moves therefore wait for `mapVisible()`.
const map = createMap("map");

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
  ["user", 444],
  ["lost-halos", 446],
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
/** The browser's own position, while Nearby is on. */
const userLayer = L.layerGroup().addTo(map);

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
  /** "pets" | "map" | "community" | "alerts" */
  view: "pets",
  /** device id -> DeviceView */
  views: new Map(),
  /** The pet the map toolbar, History and the detail sheet are about. */
  selectedId: null,
  /** The pet whose detail sheet is open, or null. */
  sheetId: null,
  accountOpen: false,
  /** Whether the selected pet's card is wanted over the live map. */
  mapCardOpen: false,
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
  /** Favorite changes in flight: device id -> the value being saved. */
  pendingFavorites: new Map(),
  /** Ring requests: device id -> { requestedAt, readyAt (epoch ms, 0 when ready), sending } */
  rings: new Map(),
  /** Tracking mode change in flight: { deviceId, mode } */
  pendingMode: null,
  /** Pets whose tracking mode this page is changing as part of something else: no toast for it. */
  quietModes: new Set(),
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
  /** Keyed rows of the selected pet's zone list: zone id -> row. */
  zoneRows: new Map(),
  zoneRowsDeviceId: null,
  /** Community pets known right now: { total, lost } */
  communityCounts: { total: 0, lost: 0 },
  /** "Locate me" was pressed before the browser knew its position. */
  locatePending: false,
};

const selectedView = () => state.views.get(state.selectedId) ?? null;
const mapVisible = () => state.view === "map";
const trackingMode = (view) => view?.device.config?.tracking_mode ?? null;
/** Live cadence: private high-frequency tracking. It is never shared and never means lost. */
const isLiveCadence = (view) => trackingMode(view) === "live";
const isLostView = (view) => isActivelyLost(view?.device);
/** The favorite flag as shown: the value being saved, else the server's. */
const isFavorite = (view) => state.pendingFavorites.get(view.device.id) ?? view.device.is_favorite === true;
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
  enabled: SAFE_ZONES_UI_ENABLED,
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

const nearby = createNearby({ onChange: onNearbyChange });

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
    // Looking at someone else's pet: put away the own pet's card, and with it Follow.
    if (state.mode === "history") setMode("live", { focus: false });
    state.mapCardOpen = false;
    renderMapCard();
    showView("map", { fit: false });
  },
  onChange: (counts) => {
    state.communityCounts = counts;
    renderCommunitySummary();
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

/** The public Lost & Found: all a visitor sees, and a view of its own for owners. */
const lostFound = createLostFound({
  api,
  createMap,
  getOwner: () => state.owner,
  getPets: () =>
    state.snapshotLoaded
      ? [...state.views.values()].map((view) => ({
          id: view.device.id,
          name: view.device.name,
          isLost: isLostView(view),
          isPrivate: view.device.map_visibility === "private",
          position: hasLocation(view.latest)
            ? { latitude: view.latest.latitude, longitude: view.latest.longitude }
            : null,
        }))
      : null,
  reportCollarLost: (deviceId) => reportLost(deviceId),
  markPetFound: (deviceId) => markFound(deviceId),
  confirmAction: (options) => confirmAction(options),
  showToast: (text, options) => showToast(text, options),
  onSignIn: (intent) => signInFor(intent),
  onConnection: (key, label) => {
    // For owners the indicator is about their own live updates.
    if (!state.owner) setConnection(key, label);
  },
});

// Pets ----------------------------------------------------------------------------------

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
    /** The marker's visible node, restyled in place. */
    pin: null,
    halo: null,
    configRequested: false,
    /** Whether the lost visuals were last rendered as actively lost. */
    lostShown: isActivelyLost(device),
  };
  trackRing(view.device, { live: false });
  return view;
}

/** Everything the cards and the detail sheet say about a pet, as plain values. */
function petModel(view) {
  const { device, latest } = view;
  const now = Date.now();
  const lost = lostState(device, now);
  const ring = state.rings.get(device.id);
  return {
    id: device.id,
    name: device.name,
    color: view.color,
    favorite: isFavorite(view),
    seen: lastSeenLabel(latest),
    seenAgo: latest ? fmt.formatAgo(latest.recorded_at) : null,
    seenTitle: latest ? `Latest fix: ${fmt.formatTime(latest.recorded_at)}` : "No fix received yet",
    lost,
    lostLeft:
      lost === "active" && device.lost_expires_at
        ? `${formatRemaining(Date.parse(device.lost_expires_at) - now)} left`
        : null,
    lostPending: state.pendingLost?.deviceId === device.id,
    battery: batteryStatus(latest, device.battery_tier),
    connection: connectionStatus(latest, device.config, now),
    proximity: proximityStatus(latest, nearby.position),
    zone: zoneSummary(view.zones, view.zoneStatus),
    power: powerStatus(device, now),
    ring: {
      sending: ring?.sending === true,
      readyAt: ring?.readyAt ?? 0,
      requestedAgo: device.ring_requested_at ? fmt.formatAgo(device.ring_requested_at) : null,
    },
  };
}

/** Refresh one pet wherever it is shown: its card, the map card and the sheet's summary. */
function renderPet(view) {
  const pet = petModel(view);
  petsView.update(pet);
  if (view.device.id === state.selectedId) renderMapCard();
  if (view.device.id === state.sheetId) sheetSummary.render(pet, nearby.status);
}

/** Refresh the whole My Pets view: cards, their order and sections, and the empty state. */
function renderPets() {
  const views = [...state.views.values()].sort((a, b) => byNewest(a.device, b.device));
  petsView.render(views.map(petModel));
  ui.petsLoading.hidden = state.snapshotLoaded;
  ui.empty.hidden = views.length > 0 || !state.snapshotLoaded;
  renderNearbyBar();
  renderHistoryPets();
  lostFound.onPetsChange();
}

const petsView = createPetsView({
  elements: {
    count: $("pet-count"),
    favorites: $("favorites-section"),
    favoritesGrid: $("favorites-grid"),
    others: $("pets-section"),
    othersTitle: $("other-pets-title"),
    othersGrid: $("pets-grid"),
  },
  actions: { open: openSheet, toggleFavorite, ring: ringPet, showOnMap, markFound },
});

const mapCard = createMapCard({
  elements: {
    root: $("map-pet"),
    avatar: $("map-pet-avatar"),
    name: $("map-pet-name"),
    seen: $("map-pet-seen"),
    favorite: $("map-pet-favorite"),
    chips: $("map-pet-chips"),
    ring: $("map-pet-ring"),
    ringLabel: $("map-pet-ring-label"),
    details: $("map-pet-details"),
    report: $("map-pet-report"),
    found: $("map-pet-found"),
  },
  actions: { open: openSheet, toggleFavorite, ring: ringPet, reportLost, markFound },
});

const sheetSummary = createSheetSummary({
  elements: {
    avatar: $("pet-sheet-avatar"),
    name: $("pet-sheet-name"),
    seen: $("pet-sheet-seen"),
    favorite: $("pet-sheet-favorite"),
    batteryTile: $("tile-battery"),
    battery: $("tile-battery-value"),
    batteryMeter: $("tile-battery-meter"),
    connectionTile: $("tile-connection"),
    connection: $("tile-connection-value"),
    connectionAgo: $("tile-connection-ago"),
    proximityTile: $("tile-proximity"),
    proximity: $("tile-proximity-value"),
    proximityDetail: $("tile-proximity-detail"),
    enableNearby: $("tile-enable-nearby"),
    ring: $("action-ring"),
    ringLabel: $("action-ring-label"),
    map: $("action-map"),
    history: $("action-history"),
    ringStatus: $("ring-status"),
    ringLast: $("ring-last"),
  },
  actions: { toggleFavorite, ring: ringPet, showOnMap, showHistory, enableNearby: () => nearby.enable() },
});

// Favorites --------------------------------------------------------------------------------

/** Show the change at once; a failed save puts the pet back where it was. */
async function toggleFavorite(deviceId) {
  const view = state.views.get(deviceId);
  if (!view || state.pendingFavorites.has(deviceId)) return;
  const next = !isFavorite(view);
  const generation = state.sessionGeneration;
  const showChange = () => {
    renderPets();
    const current = state.views.get(deviceId);
    if (current) renderPet(current);
  };
  state.pendingFavorites.set(deviceId, next);
  showChange();
  try {
    const updated = await api.setFavorite(deviceId, next);
    if (generation !== state.sessionGeneration) return;
    onDeviceUpdated(updated);
  } catch (error) {
    if (generation !== state.sessionGeneration) return;
    showToast(
      `Could not ${next ? "add" : "remove"} ${view.device.name} ${next ? "to" : "from"} favorites: ${error.message}`,
      { tone: "danger" },
    );
  } finally {
    if (generation === state.sessionGeneration) {
      state.pendingFavorites.delete(deviceId);
      showChange();
    }
  }
}

// Ring requests ----------------------------------------------------------------------------
//
// The server records a request and starts a 15 s cooldown. Collars cannot
// play a sound yet, so the copy only ever says that the request is queued.

let ringTimer = null;

/**
 * Follow `ring_requested_at`. A value that just arrived (`live`) starts a full
 * cooldown on this browser's own clock; one loaded with the page is compared
 * with the clock, so the countdown survives a reload.
 */
function trackRing(device, { live }) {
  const requestedAt = device.ring_requested_at ?? null;
  const ring = state.rings.get(device.id) ?? { requestedAt: null, readyAt: 0, sending: false };
  if (requestedAt !== ring.requestedAt) {
    ring.requestedAt = requestedAt;
    ring.readyAt = live && requestedAt ? Date.now() + RING_COOLDOWN_S * 1000 : ringReadyAt(requestedAt);
  }
  state.rings.set(device.id, ring);
  startRingTimer();
}

/** Tick the countdowns while any cooldown runs. */
function startRingTimer() {
  if (ringTimer !== null || ![...state.rings.values()].some((ring) => ring.readyAt > 0)) return;
  ringTimer = setInterval(() => {
    let running = false;
    for (const [deviceId, ring] of state.rings) {
      if (ring.readyAt === 0) continue;
      if (ring.readyAt <= Date.now()) ring.readyAt = 0;
      else running = true;
      const view = state.views.get(deviceId);
      if (view) renderPet(view);
    }
    if (!running) {
      clearInterval(ringTimer);
      ringTimer = null;
    }
  }, RING_TICK_MS);
}

async function ringPet(deviceId) {
  const view = state.views.get(deviceId);
  const ring = state.rings.get(deviceId);
  if (!view || !ring || ring.sending || ring.readyAt > Date.now()) return;
  // Browsers only allow audio that was unlocked inside the click itself.
  notifications.unlockAudio();
  const name = view.device.name;
  const generation = state.sessionGeneration;
  ring.sending = true;
  renderPet(view);
  try {
    const result = await api.ringDevice(deviceId);
    if (generation !== state.sessionGeneration) return;
    onDeviceUpdated(result?.device);
    notifications.ringFeedback();
    // The open sheet says the same under the button.
    if (state.sheetId !== deviceId) showToast(`${name}: ${RING_QUEUED_TEXT}. Collars do not play a sound yet.`);
  } catch (error) {
    if (generation !== state.sessionGeneration) return;
    if (error.status === 429) {
      const wait = error.retryAfter ?? RING_COOLDOWN_S;
      ring.readyAt = Date.now() + wait * 1000;
      startRingTimer();
      showToast(`A ring was already requested for ${name}. You can ask again in ${wait} s.`, { tone: "warning" });
    } else {
      showToast(`Could not request a ring for ${name}: ${error.message}`, { tone: "danger" });
    }
  } finally {
    ring.sending = false;
    const current = state.views.get(deviceId);
    if (current) renderPet(current);
  }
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
  layer.on("click", () => openMapCard(view.device.id));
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
        pane: "lost-halos",
        radius: 30,
        className: "lost-halo",
        color: LOST_COLOR,
        weight: 2,
        fillColor: LOST_COLOR,
        fillOpacity: 0.2,
        interactive: false,
      }).addTo(liveLayer);
    } else {
      view.halo.setLatLng(latlng);
    }
  } else if (view.halo) {
    liveLayer.removeLayer(view.halo);
    view.halo = null;
  }
}

/** A pet's marker: its paw avatar, inside a 44 px target. */
function createPetMarker(view, latlng) {
  view.pin = h("span", { className: "pet-pin", style: { background: view.color } }, icon("paw", { size: 18 }));
  const marker = L.marker(latlng, {
    pane: "fixes",
    // DivIcon content is a DOM node, never an HTML string.
    icon: L.divIcon({ className: "pet-pin-icon", html: view.pin, iconSize: [44, 44], tooltipAnchor: [0, -18] }),
    riseOnHover: true,
  });
  marker.bindTooltip(() => h("span", {}, view.device.name), { direction: "top" });
  const open = () => openMapCard(view.device.id);
  marker.on("click", open);
  marker.on("keypress", (event) => {
    if (event.originalEvent.key === "Enter") open();
  });
  // The element exists only while the live layer is on the map.
  marker.on("add", () => marker.getElement()?.setAttribute("aria-label", `${view.device.name}: show its card`));
  return marker;
}

/** Restyle a pet's marker for its selection and lost state. */
function syncPin(view) {
  if (!view.marker) return;
  const selected = view.device.id === state.selectedId;
  view.pin.classList.toggle("pet-pin--selected", selected);
  view.pin.classList.toggle("pet-pin--lost", isLostView(view));
  view.marker.setZIndexOffset(selected ? 1000 : 0);
}

/** Move the marker and accuracy ring to `point` and refresh everything shown for it. */
function setLatest(view, point) {
  view.latest = point;
  const latlng = [point.latitude, point.longitude];

  if (!view.marker) {
    view.marker = createPetMarker(view, latlng).addTo(liveLayer);
    syncPin(view);
  } else {
    view.marker.setLatLng(latlng);
  }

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
  renderPet(view);
  if (view.device.id === state.selectedId) {
    renderZoneRows(view);
    renderCollar(view);
  }
}

function addView(view) {
  state.views.set(view.device.id, view);
  styleSelection(view);
}

function removeView(view) {
  // Layers must leave the group itself: removing them from the map would let
  // them reappear the next time the live layer is shown.
  for (const layer of [view.trail, view.marker, view.accuracy, view.halo]) {
    if (layer) liveLayer.removeLayer(layer);
  }
  for (const { layer } of view.zones.values()) layer.remove();
  state.views.delete(view.device.id);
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
    if (state.mode === "history") {
      if (mapVisible()) historyExplorer.enter(view);
      else setMode("live", { focus: false });
    }
  }
  renderSelected();
  ensureConfig(view);
  if (focus && state.mode === "live") focusView(view);
}

/** Emphasise the selected pet's trail and marker. */
function styleSelection(view) {
  const selected = view.device.id === state.selectedId;
  view.trail.setStyle({ opacity: selected ? 0.9 : 0.4, weight: selected ? 4 : 3 });
  syncPin(view);
}

/** Pick a pet when none is selected (or the selected one is gone). */
function ensureSelection() {
  if (state.selectedId && state.views.has(state.selectedId)) {
    for (const view of state.views.values()) styleSelection(view);
    renderSelected();
    return;
  }
  state.selectedId = null;
  state.mapCardOpen = false;
  const views = [...state.views.values()];
  const choice = views.find((view) => view.latest) ?? views[0];
  if (choice) selectDevice(choice.device.id, { focus: false });
  else renderSelected();
}

/** Center the (visible) map on a pet, or on its safe zones before its first fix. */
function focusView(view, options = {}) {
  if (!view || !mapVisible()) return false;
  if (view.latest) {
    map.setView(
      [view.latest.latitude, view.latest.longitude],
      Math.max(map.getZoom(), state.viewInitialized ? PET_ZOOM : FIX_ZOOM),
      options,
    );
  } else if (view.zones.size > 0) {
    const bounds = L.latLngBounds([]);
    for (const { layer } of view.zones.values()) bounds.extend(layer.getBounds());
    map.fitBounds(bounds, { padding: [40, 40], maxZoom: FIX_ZOOM, ...options });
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

/** Follow belongs to the map card: without it the camera stays where the user left it. */
const isFollowed = (view) =>
  state.follow &&
  state.mapCardOpen &&
  state.mode === "live" &&
  view?.device.id === state.selectedId &&
  !zoneEditor.isActive();

ui.follow.addEventListener("change", () => {
  state.follow = ui.follow.checked;
  const view = selectedView();
  if (isFollowed(view) && view.latest) map.panTo([view.latest.latitude, view.latest.longitude]);
});

// Dragging the map means the user wants to look elsewhere.
map.on("dragstart", () => setFollow(false));

// Selected pet over the map -----------------------------------------------------------------

function renderMapCard() {
  const view = selectedView();
  const shown = view && state.mapCardOpen && state.mode === "live" && !zoneEditor.isActive();
  mapCard.render(shown ? petModel(view) : null);
}

/** Select a pet from its marker or zone and slide its card up. */
function openMapCard(deviceId) {
  if (zoneEditor.isActive()) return;
  state.mapCardOpen = true;
  selectDevice(deviceId, { focus: false });
}

ui.mapPetClose.addEventListener("click", () => {
  state.mapCardOpen = false;
  renderMapCard();
});

/** "View on map": the live map, centered on the pet, with its card. */
function showOnMap(deviceId) {
  const view = state.views.get(deviceId);
  if (!view) return;
  closeOverlays();
  if (state.mode === "history") setMode("live", { focus: false });
  zoneEditor.close();
  showView("map", { fit: !view.latest && view.zones.size === 0 });
  state.mapCardOpen = true;
  selectDevice(deviceId, { focus: true });
  if (!view.latest) showToast(`${view.device.name} has no location yet: its collar has not reported a fix.`);
}

/** "History": the map in playback mode for this pet. */
function showHistory(deviceId) {
  if (!state.views.has(deviceId)) return;
  closeOverlays();
  showView("map", { fit: false });
  selectDevice(deviceId, { focus: false });
  setMode("history");
}

/** "View Map": the live map with community pets switched on. */
function openCommunityMap() {
  if (state.mode === "history") setMode("live", { focus: false });
  state.mapCardOpen = false;
  renderMapCard();
  community.setEnabled(true);
  showView("map");
}

ui.viewMap.addEventListener("click", openCommunityMap);
ui.communityOpen.addEventListener("click", openCommunityMap);
ui.emptyViewMap.addEventListener("click", openCommunityMap);
ui.mapBack.addEventListener("click", () => showView("pets"));

// Live / History map mode ----------------------------------------------------------------

function setMode(mode, { focus = true } = {}) {
  if (mode === state.mode) return;
  if (mode === "history") {
    const view = selectedView();
    if (!view) {
      showToast("Add a pet to explore its history.");
      return;
    }
    zoneEditor.close();
    state.mode = "history";
    liveLayer.remove();
    community.setSuspended(true);
    historyExplorer.enter(view);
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
  renderMapCard();
}

function renderModeSwitch() {
  const history = state.mode === "history";
  ui.viewLive.setAttribute("aria-pressed", String(!history));
  ui.viewHistory.setAttribute("aria-pressed", String(history));
  ui.viewHistory.disabled = !selectedView();
  ui.mapArea.dataset.mode = state.mode;
  renderHistoryPets();
  renderLiveChip();
}

/** The history card's pet picker, for owners with more than one pet. */
function renderHistoryPets() {
  const views = [...state.views.values()].sort((a, b) => byNewest(a.device, b.device));
  const several = views.length > 1;
  ui.historyPet.hidden = !several;
  ui.historyDevice.hidden = several;
  const current = [...ui.historyPet.options];
  if (
    current.length !== views.length ||
    views.some(({ device }, i) => device.id !== current[i].value || device.name !== current[i].textContent)
  ) {
    ui.historyPet.replaceChildren(...views.map(({ device }) => h("option", { value: device.id }, device.name)));
  }
  ui.historyPet.value = state.selectedId ?? "";
}

ui.viewLive.addEventListener("click", () => setMode("live"));
ui.viewHistory.addEventListener("click", () => setMode("history"));
ui.historyPet.addEventListener("change", () => selectDevice(ui.historyPet.value, { focus: false }));

/**
 * Pets for the map badge: yours that are reported lost, or (when none is)
 * yours on Live tracking.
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
  // Cycle through the listed pets on repeated clicks.
  const index = views.findIndex((view) => view.device.id === state.selectedId);
  const next = views[(index + 1) % views.length];
  showOnMap(next.device.id);
});

// Nearby: the browser's own position --------------------------------------------------------

const NEARBY_TEXT = {
  off: "Enable your location to see which pets are nearby",
  requesting: "Waiting for your location...",
  active: "Nearby active",
  unavailable: "Your location is not available right now. Still trying...",
  denied: "Location is blocked for this site. Allow it in your browser settings, then try again.",
};

function renderNearbyBar() {
  const status = nearby.status;
  // Distances are to your own pets, so there is nothing to offer without any.
  ui.nearbyBar.hidden = status === "unsupported" || state.views.size === 0;
  ui.nearbyBar.dataset.state = status;
  const text = NEARBY_TEXT[status] ?? "";
  if (ui.nearbyText.textContent !== text) ui.nearbyText.textContent = text;
  ui.nearbyBar.title = "Your location stays in this browser: it is never sent to the server.";
  const idle = status === "off" || status === "denied";
  ui.nearbyEnable.hidden = !idle;
  ui.nearbyEnable.textContent = status === "denied" ? "Try again" : "Enable Nearby";
  ui.nearbyDisable.hidden = idle;
  ui.nearbyDisable.textContent = status === "requesting" ? "Cancel" : "Turn off";
}

/** Draw (or remove) "you are here". */
function syncUserMarker() {
  userLayer.clearLayers();
  const position = nearby.position;
  if (!position) return;
  const latlng = [position.latitude, position.longitude];
  if (position.accuracy_m > 15) {
    L.circle(latlng, {
      pane: "user",
      radius: position.accuracy_m,
      color: USER_COLOR,
      weight: 1,
      opacity: 0.4,
      fillColor: USER_COLOR,
      fillOpacity: 0.08,
      interactive: false,
    }).addTo(userLayer);
  }
  L.circleMarker(latlng, {
    pane: "user",
    radius: 8,
    className: "user-dot",
    color: "#ffffff",
    weight: 3,
    fillColor: USER_COLOR,
    fillOpacity: 1,
  })
    .bindTooltip("You are here", { direction: "top", offset: [0, -8] })
    .addTo(userLayer);
}

function onNearbyChange() {
  const status = nearby.status;
  renderNearbyBar();
  syncUserMarker();
  renderCommunitySummary();
  for (const view of state.views.values()) renderPet(view);
  ui.locateMe.setAttribute("aria-pressed", String(status === "active"));
  ui.locateMe.setAttribute("aria-busy", String(status === "requesting"));
  if (status === "denied" && (state.locatePending || state.sheetId !== null)) {
    showToast(NEARBY_TEXT.denied, { tone: "warning" });
  }
  if (status === "denied" || status === "off") state.locatePending = false;
  if (state.locatePending && nearby.position) centerOnUser();
}

function centerOnUser() {
  state.locatePending = false;
  if (!mapVisible()) return;
  setFollow(false);
  map.setView([nearby.position.latitude, nearby.position.longitude], Math.max(map.getZoom(), PET_ZOOM));
  state.viewInitialized = true;
}

ui.nearbyEnable.addEventListener("click", () => nearby.enable());
ui.nearbyDisable.addEventListener("click", () => nearby.disable());
ui.locateMe.addEventListener("click", () => {
  if (nearby.status === "unsupported") {
    showToast("This browser cannot share its location.", { tone: "warning" });
  } else if (nearby.position) {
    centerOnUser();
  } else {
    state.locatePending = true;
    nearby.enable();
  }
});

/** "8 pets shared by other owners · 1 lost right now · 3 within 5 km of you" */
function renderCommunitySummary() {
  const { total, lost } = state.communityCounts;
  const count = total >= COMMUNITY_LIMIT ? `${COMMUNITY_LIMIT}+` : String(total);
  const parts = [
    total === 0
      ? "No pets are shared by other owners right now"
      : `${count} ${total === 1 ? "pet" : "pets"} shared by other owners`,
  ];
  if (lost > 0) parts.push(`${lost} lost right now`);
  const position = nearby.position;
  if (position && total > 0) {
    const close = community.countWithin(position.latitude, position.longitude, NEARBY_COMMUNITY_M);
    parts.push(`${close} within ${fmt.formatDistance(NEARBY_COMMUNITY_M).replace(".00", "")} of you`);
  }
  ui.communitySummary.textContent = parts.join(" · ");
  ui.viewMapBadge.hidden = total === 0;
  ui.viewMapBadge.classList.toggle("map-badge--lost", lost > 0);
  ui.viewMapBadge.textContent = lost > 0 ? `${lost} lost` : count;
  ui.viewMapBadge.title = parts.join(" · ");
}

// Pet detail sheet -------------------------------------------------------------------------

let sheetReturnFocus = null;

function openSheet(deviceId) {
  const view = state.views.get(deviceId);
  if (!view) return;
  closeAccountPanel({ restoreFocus: false });
  // Reopening for another pet keeps the element that opened the first one.
  if (state.sheetId === null) sheetReturnFocus = document.activeElement;
  state.sheetId = deviceId;
  selectDevice(deviceId, { focus: false });
  ui.sheet.hidden = false;
  ui.sheetBody.scrollTop = 0;
  syncInert();
  ui.sheetClose.focus({ preventScroll: true });
}

function closeSheet({ restoreFocus = true } = {}) {
  if (state.sheetId === null) return;
  state.sheetId = null;
  ui.sheet.hidden = true;
  syncInert();
  const target = sheetReturnFocus;
  sheetReturnFocus = null;
  if (restoreFocus && target?.isConnected) target.focus({ preventScroll: true });
}

ui.sheetClose.addEventListener("click", () => closeSheet());
ui.sheetBackdrop.addEventListener("click", () => closeSheet());

/** Refresh everything that shows the selected pet: the map toolbar and card, and the sheet. */
function renderSelected() {
  const view = selectedView();
  renderModeSwitch();
  renderMapCard();
  if (!view) {
    closeSheet({ restoreFocus: false });
    state.zoneRows.clear();
    state.zoneRowsDeviceId = null;
    ui.zoneList.replaceChildren();
    return;
  }
  if (view.device.id === state.sheetId) sheetSummary.render(petModel(view), nearby.status);
  renderLostControl(view);
  renderPowerControl(view);
  renderSharing(view);
  renderIntervals(view);
  renderZoneRows(view);
  renderCollar(view);
}

/** The collar linked to the pet, and the details of its latest fix. */
function renderCollar(view) {
  const { device, latest } = view;
  const facts = [["Hardware ID", h("code", {}, device.hardware_id)]];
  if (typeof device.has_token === "boolean") {
    facts.push([
      "Collar status",
      h(
        "span",
        { className: `collar-state collar-state--${device.has_token ? "paired" : "unpaired"}` },
        device.has_token ? "Paired" : "No token",
      ),
    ]);
  }
  if (device.created_at) facts.push(["Added", fmt.formatTime(device.created_at).slice(0, 10)]);
  if (latest) {
    facts.push(
      ["Latest fix", fmt.formatTime(latest.recorded_at)],
      ["Coordinates", fmt.formatCoordinates(latest)],
      ["Accuracy", fmt.formatAccuracy(latest)],
      ["Speed", fmt.formatSpeed(latest)],
    );
  }
  ui.collarFacts.replaceChildren(
    ...facts.map(([label, value]) => h("div", {}, h("dt", {}, label), h("dd", {}, value))),
  );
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
  renderPet(view);
  syncHalo(view);
  renderLiveChip();
  if (view.device.id === state.selectedId) {
    renderPowerControl(view);
    renderSharing(view);
    renderIntervals(view);
  }
  if (previousMode && previousMode !== config.tracking_mode) announceMode(view, config);
}

function announceMode(view, config) {
  if (state.quietModes.has(view.device.id)) return;
  const name = view.device.name;
  switch (config.tracking_mode) {
    case "eco":
      return showToast(
        `Power Saving Mode is on for ${name}: its collar checks in every ${fmt.formatInterval(config.eco_interval_s)}.`,
        { tone: "success" },
      );
    case "live": {
      const every = fmt.formatInterval(config.live_interval_s);
      return showToast(
        isLostView(view)
          ? `${name} is reported lost: its collar will report every ${every}.`
          : `${name} is on Live tracking (every ${every}). This is private: it does not report ${name} lost or share its location.`,
        { tone: "live" },
      );
    }
    default:
      return showToast(
        `Power Saving Mode is off for ${name}: its collar checks in every ${fmt.formatInterval(config.normal_interval_s)}.`,
      );
  }
}

// Power Saving Mode ------------------------------------------------------------------------
//
// A single switch over the API's tracking modes: on is `eco`, off is
// `normal`. `live` belongs to lost reports (or was set outside this app).

function powerHelp(view, pending) {
  const config = view.device.config;
  if (!config) return "Collar settings are not available yet.";
  if (isLostView(view)) return "Paused while Lost Mode (Live tracking) is active.";
  if (pending) return "Saving...";
  switch (config.tracking_mode) {
    case "eco":
      return `Checks in every ${fmt.formatInterval(config.eco_interval_s)} for longer battery life (recommended).`;
    case "live":
      return `The collar is on Live tracking (every ${fmt.formatInterval(config.live_interval_s)}). Turn this on to save battery.`;
    default:
      return `Off: checks in every ${fmt.formatInterval(config.normal_interval_s)} and uses more battery.`;
  }
}

function renderPowerControl(view) {
  const pending = state.pendingMode?.deviceId === view.device.id ? state.pendingMode.mode : null;
  const paused = isLostView(view);
  ui.powerSaving.checked = (pending ?? trackingMode(view)) === "eco";
  // Not disabled while saving, which would drop keyboard focus.
  ui.powerSaving.disabled = !view.device.config || paused;
  ui.powerSaving.setAttribute("aria-busy", String(pending !== null));
  ui.powerSaving.closest(".toggle-row").classList.toggle("is-paused", paused);
  const help = powerHelp(view, pending !== null);
  if (ui.powerHelp.textContent !== help) ui.powerHelp.textContent = help;
}

async function setPowerSaving(on) {
  const view = selectedView();
  if (!view) return;
  const mode = on ? "eco" : "normal";
  if (state.pendingMode || isLostView(view) || trackingMode(view) === mode) {
    renderPowerControl(view);
    return;
  }
  const deviceId = view.device.id;
  const generation = state.sessionGeneration;
  state.pendingMode = { deviceId, mode };
  renderPowerControl(view);
  try {
    const config = await api.patchConfig(deviceId, { tracking_mode: mode });
    if (generation !== state.sessionGeneration) return;
    applyConfig(withDeviceId(config, deviceId));
  } catch (error) {
    if (generation !== state.sessionGeneration) return;
    showToast(`Could not turn Power Saving Mode ${on ? "on" : "off"} for ${view.device.name}: ${error.message}`, {
      tone: "danger",
    });
  } finally {
    if (generation === state.sessionGeneration) {
      state.pendingMode = null;
      const current = selectedView();
      if (current) renderPowerControl(current);
    }
  }
}

ui.powerSaving.addEventListener("change", () => setPowerSaving(ui.powerSaving.checked));

/**
 * Turn Power Saving on as part of another action (adding or finding a pet),
 * without its own toast. Resolves with null, or the error: the action itself
 * has already succeeded.
 */
async function restorePowerSaving(deviceId) {
  const generation = state.sessionGeneration;
  state.quietModes.add(deviceId);
  try {
    const config = await api.patchConfig(deviceId, { tracking_mode: "eco" });
    if (generation === state.sessionGeneration) applyConfig(withDeviceId(config, deviceId));
    return null;
  } catch (error) {
    return error;
  } finally {
    state.quietModes.delete(deviceId);
  }
}

// Community map sharing -------------------------------------------------------------------

function sharingHelp(view, visibility, approximate) {
  const name = view.device.name;
  const lost = isLostView(view);
  switch (visibility) {
    case "private":
      return `Only you can see ${name}. It never appears on the community map, not even when reported lost.`;
    case "lost_only":
      return lost
        ? `${name} is reported lost, so anyone can see its exact location right now. It is hidden again once you mark it as found or the report expires.`
        : `Hidden from other users unless you report ${name} lost; then its exact location is public until it is found or the report expires.`;
    default:
      if (lost) return `${name} is reported lost, so anyone can see its exact location right now.`;
      return approximate
        ? "Blurs position to a ~150 m area for other users. Exact coordinates are public only while the pet is reported lost."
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
  if (button && SHARING_VALUES.has(button.dataset.visibility)) setSharing({ map_visibility: button.dataset.visibility });
});
ui.approximateToggle.addEventListener("change", () => {
  const view = selectedView();
  const desired = ui.approximateToggle.checked;
  // Show the stored value until the server confirms the change.
  if (view) ui.approximateToggle.checked = view.device.approximate_location !== false;
  setSharing({ approximate_location: desired });
});

// Lost Mode ---------------------------------------------------------------------------------
//
// Reporting a pet lost is its own action: the server shares the pet's exact
// location on the community map (unless sharing is Private) until the report
// expires or the pet is marked as found, and switches the collar to Live
// tracking. Marking it as found also puts Power Saving back on.

/** Local date and time without seconds: "2026-12-18 14:05". */
const formatClock = (iso) => fmt.formatTime(iso).slice(0, 16);

function lostDetail(device, status) {
  const isPrivate = device.map_visibility === "private";
  const expires = device.lost_expires_at;
  if (status === "active") {
    const left = expires
      ? `${formatRemaining(Date.parse(expires) - Date.now())} left (until ${formatClock(expires)}). `
      : "";
    return `${left}${
      isPrivate ? "Sharing is Private: not shown on any public map." : "Exact location shown on the public Lost & Found map."
    }`;
  }
  if (status === "expired") {
    return `The report expired ${fmt.formatAgo(expires)}. ${device.name} is no longer shown as lost on the community map.`;
  }
  return isPrivate
    ? `Sharing is Private: other users will not see ${device.name}, only its collar switches to Live tracking.`
    : `A report lasts 24 hours, or until you mark ${device.name} as found.`;
}

function renderLostControl(view) {
  const device = view.device;
  const status = lostState(device);
  const pending = state.pendingLost?.deviceId === device.id ? state.pendingLost.action : null;

  ui.lostControl.dataset.state = status;
  ui.lostControl.setAttribute("aria-busy", String(Boolean(pending)));
  ui.lostTitle.hidden = status === "idle";
  ui.lostTitle.textContent =
    status === "active" ? "LOST · Live Tracking" : status === "expired" ? "Lost report expired" : "";
  ui.lostDetail.textContent = lostDetail(device, status);

  ui.lostReport.hidden = status === "active";
  ui.lostReport.disabled = Boolean(pending);
  ui.lostReport.replaceChildren(
    icon("siren", { size: 18 }),
    pending === "report" ? "Reporting..." : status === "expired" ? "Report Lost again" : "Report Lost (Start Live)",
  );
  ui.lostFound.hidden = status === "idle";
  ui.lostFound.disabled = Boolean(pending);
  ui.lostFound.replaceChildren(icon("check", { size: 18 }), pending === "found" ? "Saving..." : "Mark as Found");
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
  return `For the next 24 hours, anyone will see ${name}'s exact location on the public Lost & Found map, even without an account, so they can help find it. ${cadence} You can mark ${name} as found at any time.`;
}

/** Re-render a pet whose lost report changed (or was changed by a request). */
function renderLostChange(deviceId) {
  const view = state.views.get(deviceId);
  if (!view) return;
  view.lostShown = isLostView(view);
  renderPet(view);
  syncHalo(view);
  syncPin(view);
  renderLiveChip();
  if (deviceId === state.selectedId) {
    renderLostControl(view);
    renderPowerControl(view);
    renderSharing(view);
  }
}

/** Confirm and report a pet lost. Resolves with whether it was reported. */
async function reportLost(deviceId) {
  const view = state.views.get(deviceId);
  if (!view || state.pendingLost) return false;
  const name = view.device.name;
  const again = lostState(view.device) === "expired";
  const confirmed = await confirmAction({
    title: again ? `Report ${name} lost again?` : `Report ${name} as lost?`,
    message: lostConfirmation(view),
    confirmLabel: again ? "Report Lost again" : "Report Lost",
  });
  if (!confirmed || state.pendingLost || !state.views.has(deviceId)) return false;
  const generation = state.sessionGeneration;
  state.pendingLost = { deviceId, action: "report" };
  state.quietModes.add(deviceId);
  renderLostChange(deviceId);
  try {
    const updated = await api.markLost(deviceId);
    if (generation !== state.sessionGeneration) return false;
    onDeviceUpdated(updated);
    const device = state.views.get(deviceId)?.device ?? updated ?? {};
    const until = device.lost_expires_at ? `until ${formatClock(device.lost_expires_at)}` : "for 24 h";
    showToast(
      device.map_visibility === "private"
        ? `${name} is reported lost. Sharing is Private, so it stays off the community map.`
        : `${name} is reported lost: anyone can see its exact location on the public Lost & Found map ${until}.`,
      { tone: "live" },
    );
    return true;
  } catch (error) {
    if (generation !== state.sessionGeneration) return false;
    showToast(`Could not report ${name} as lost: ${error.message}`, { tone: "danger" });
    return false;
  } finally {
    if (generation === state.sessionGeneration) {
      state.pendingLost = null;
      state.quietModes.delete(deviceId);
      renderLostChange(deviceId);
    }
  }
}

async function markFound(deviceId) {
  const view = state.views.get(deviceId);
  if (!view || state.pendingLost) return;
  const name = view.device.name;
  const generation = state.sessionGeneration;
  state.pendingLost = { deviceId, action: "found" };
  // The server first goes back to its default cadence; only the result matters.
  state.quietModes.add(deviceId);
  renderLostChange(deviceId);
  try {
    const updated = await api.clearLost(deviceId);
    if (generation !== state.sessionGeneration) return;
    onDeviceUpdated(updated);
    const powerError = await restorePowerSaving(deviceId);
    if (generation !== state.sessionGeneration) return;
    if (powerError) {
      showToast(`${name} is marked as found, but Power Saving Mode could not be turned on: ${powerError.message}`, {
        tone: "warning",
      });
    } else {
      showToast(`${name} is marked as found. Power Saving Mode is back on.`, { tone: "success" });
    }
  } catch (error) {
    if (generation !== state.sessionGeneration) return;
    showToast(`Could not mark ${name} as found: ${error.message}`, { tone: "danger" });
  } finally {
    if (generation === state.sessionGeneration) {
      state.pendingLost = null;
      state.quietModes.delete(deviceId);
      renderLostChange(deviceId);
    }
  }
}

ui.lostReport.addEventListener("click", () => {
  if (state.sheetId !== null) reportLost(state.sheetId);
});
ui.lostFound.addEventListener("click", () => {
  if (state.sheetId !== null) markFound(state.sheetId);
});

/**
 * Lost reports expire on the server's clock without any event, and ages,
 * countdowns and connection states change with time alone: refresh them all.
 */
function refreshTimes() {
  for (const view of state.views.values()) {
    if (isLostView(view) !== view.lostShown) renderLostChange(view.device.id);
    else renderPet(view);
  }
  const view = selectedView();
  if (view) renderLostControl(view);
}

// Advanced intervals ------------------------------------------------------------------------
//
// Only the Live and Power Saving intervals are shown. The API has a third one
// between them, which `intervalsPatch` moves when its rules require it.

const INTERVAL_FIELDS = [LIVE_INTERVAL, SAVING_INTERVAL];

function readIntervals() {
  const values = {};
  let error = null;
  for (const field of INTERVAL_FIELDS) {
    const input = ui.intervalInputs[field.key];
    const raw = input.value.trim();
    const value = Number(raw);
    let message = null;
    if (raw === "" || !Number.isInteger(value)) {
      message = `The ${field.label} interval must be a whole number of seconds.`;
    } else if (value < field.min || value > field.max) {
      message = `The ${field.label} interval must be between ${field.min} and ${field.max} s.`;
    }
    if (message) input.setAttribute("aria-invalid", "true");
    else input.removeAttribute("aria-invalid");
    error ??= message;
    values[field.key] = value;
  }
  return { values, error };
}

/** The config changes the form stands for right now; empty when there are none. */
const pendingIntervals = (config, values) =>
  INTERVAL_FIELDS.some((field) => values[field.key] !== config[field.key])
    ? intervalsPatch(config, values.live_interval_s, values.eco_interval_s)
    : {};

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
  const changed = !error && Object.keys(pendingIntervals(config, values)).length > 0;
  const message = error ?? state.intervalsServerError;
  ui.intervalsError.textContent = message ?? "";
  ui.intervalsError.hidden = !message;
  ui.intervalsSave.disabled = !changed || state.intervalsSaving;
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
  const patch = pendingIntervals(config, values);
  if (Object.keys(patch).length === 0) return;

  const deviceId = view.device.id;
  const generation = state.sessionGeneration;
  state.intervalsSaving = true;
  state.intervalsServerError = null;
  renderIntervals(view);
  try {
    const updated = await api.patchConfig(deviceId, patch);
    if (generation !== state.sessionGeneration) return;
    if (deviceId === state.selectedId) state.intervalsDirty = false;
    applyConfig(withDeviceId(updated, deviceId));
    showToast(`Intervals saved for ${view.device.name}.`, { tone: "success" });
  } catch (saveError) {
    if (generation !== state.sessionGeneration) return;
    if (deviceId === state.selectedId) state.intervalsServerError = saveError.message;
    else showToast(`Could not save the intervals for ${view.device.name}: ${saveError.message}`, { tone: "danger" });
  } finally {
    if (generation === state.sessionGeneration) {
      state.intervalsSaving = false;
      renderIntervals(selectedView());
    }
  }
});

// Safe zone list -----------------------------------------------------------------------------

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
  openZoneMap();
  map.fitBounds(entry.layer.getBounds(), { padding: [60, 60], maxZoom: FIX_ZOOM });
  state.viewInitialized = true;
}

/** Leave the sheet for the live map, which safe zones are drawn on. */
function openZoneMap() {
  closeOverlays();
  if (state.mode === "history") setMode("live", { focus: false });
  showView("map", { fit: false });
  setFollow(false);
}

function suggestZoneName(view) {
  const used = new Set([...view.zones.values()].map((entry) => entry.zone.name.toLowerCase()));
  return (
    ZONE_NAME_SUGGESTIONS.find((name) => !used.has(name.toLowerCase())) ?? `Safe zone ${view.zones.size + 1}`
  );
}

function startZoneDraw() {
  if (!SAFE_ZONES_UI_ENABLED) return;
  const view = selectedView();
  if (!view) return;
  openZoneMap();
  // Start around the pet, or wherever the map would open without a location.
  // Not animated: the editor then moves this view clear of its card.
  if (!focusView(view, { animate: false }) && !state.viewInitialized) fitInitialView();
  zoneEditor.open({
    mode: "create",
    deviceId: view.device.id,
    deviceName: view.device.name,
    color: view.color,
    suggestedName: suggestZoneName(view),
  });
}

function editZone(view, zoneId) {
  if (!SAFE_ZONES_UI_ENABLED) return;
  const entry = view.zones.get(zoneId);
  if (!entry) return;
  openZoneMap();
  zoneEditor.open({
    mode: "edit",
    deviceId: view.device.id,
    deviceName: view.device.name,
    color: view.color,
    zone: entry.zone,
  });
  state.viewInitialized = true;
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
  // Back to the pet the zone belongs to, one tap away from its details.
  if (!session && view) state.mapCardOpen = true;
  renderMapCard();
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

// Adding and removing pets ------------------------------------------------------------------------

function setFormError(message) {
  ui.deviceFormError.textContent = message ?? "";
  ui.deviceFormError.hidden = !message;
}

function setInvalid(input, invalid) {
  if (invalid) input.setAttribute("aria-invalid", "true");
  else input.removeAttribute("aria-invalid");
}

function openAddPetDialog() {
  ui.deviceForm.reset();
  setFormError(null);
  ui.deviceName.removeAttribute("aria-invalid");
  ui.deviceHardware.removeAttribute("aria-invalid");
  ui.deviceSubmit.disabled = false;
  ui.deviceSubmit.textContent = "Add Pet";
  ui.deviceDialog.showModal();
  ui.deviceName.focus();
}

ui.addPet.addEventListener("click", openAddPetDialog);
ui.emptyAddPet.addEventListener("click", openAddPetDialog);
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
    setFormError(!name ? "Enter the pet's name." : "Enter the ID of the associated collar, or generate one.");
    (!name ? ui.deviceName : ui.deviceHardware).focus();
    return;
  }
  setFormError(null);
  ui.deviceSubmit.disabled = true;
  ui.deviceSubmit.textContent = "Adding...";
  try {
    const created = await api.createDevice(name, hardwareId);
    const token = created?.device_token;
    const device = sanitizeDevice(created ?? {});
    ui.deviceDialog.close();
    if (device.id) {
      onDeviceCreated(device);
      petsView.reveal(device.id);
      // New pets start in Power Saving. The pet exists either way, so the
      // token is shown right away and a failure is only reported.
      restorePowerSaving(device.id).then((powerError) => {
        if (!powerError || !state.views.has(device.id)) return;
        showToast(
          `Power Saving Mode could not be turned on for ${name}: ${powerError.message}. You can turn it on from its details.`,
          { tone: "warning" },
        );
      });
    }
    showTokenDialog({
      lead: `${name} was added. Pair its collar with this token, or run the simulator with it.`,
      deviceId: device.id,
      token,
    });
  } catch (error) {
    if (error.status === 409) {
      ui.deviceHardware.setAttribute("aria-invalid", "true");
      setFormError("This collar ID is already registered. Check it, or generate a new one.");
      ui.deviceHardware.focus();
    } else {
      setFormError(error.status === 400 ? error.message : `Could not add the pet: ${error.message}`);
    }
  } finally {
    ui.deviceSubmit.disabled = false;
    ui.deviceSubmit.textContent = "Add Pet";
  }
});

/** Quote a shell argument unless it is plainly safe. */
function shellArg(value) {
  const text = String(value ?? "");
  return /^[A-Za-z0-9._:/=@+-]+$/.test(text) ? text : `'${text.replace(/'/g, "'\\''")}'`;
}

/**
 * The simulator drives an existing collar as its owner, so it needs a session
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

function showTokenDialog({ lead, deviceId, token }) {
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
    title: `Rotate the collar token for ${name}?`,
    message: "The current token stops working immediately. The collar must be paired again with the new one.",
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
      if (deviceId === state.selectedId) renderCollar(current);
    }
    showTokenDialog({
      lead: `The previous token for ${name}'s collar no longer works. Pair it again with this one.`,
      deviceId: result?.device_id ?? deviceId,
      token: result?.device_token,
    });
  } catch (error) {
    showToast(`Could not rotate the token: ${error.message}`, { tone: "danger" });
  } finally {
    ui.rotateToken.disabled = false;
  }
});

ui.removePet.addEventListener("click", async () => {
  const view = selectedView();
  if (!view) return;
  const deviceId = view.device.id;
  const name = view.device.name;
  const confirmed = await confirmAction({
    title: `Remove ${name}?`,
    message: `This removes ${name} with its safe zones, location history and alerts, and its collar token stops working. This cannot be undone.`,
    confirmLabel: "Remove Pet",
  });
  if (!confirmed) return;
  ui.removePet.disabled = true;
  try {
    await api.deleteDevice(deviceId);
    onDeviceDeleted(deviceId);
    showToast(`${name} was removed.`);
  } catch (error) {
    if (error.status === 404) onDeviceDeleted(deviceId);
    else showToast(`Could not remove ${name}: ${error.message}`, { tone: "danger" });
  } finally {
    ui.removePet.disabled = false;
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

/** The unread count as shown on badges, or "" when everything is acknowledged. */
function unreadLabel() {
  const unread = state.alerts.filter((alert) => !alert.acknowledged_at).length;
  return unread === 0 ? "" : unread > 99 ? "99+" : String(unread);
}

function renderUnread() {
  const label = unreadLabel();
  for (const badge of [ui.alertsUnread, ...ui.unreadBadges]) {
    badge.textContent = label;
    badge.hidden = label === "";
    badge.setAttribute("aria-label", `${label} unacknowledged`);
  }
  ui.ackAll.hidden = label === "" || label === "1";
  renderTitle();
}

function alertItem(alert) {
  const kind = alertKind(alert);
  const acknowledged = Boolean(alert.acknowledged_at);
  const name = state.views.get(alert.device_id)?.device.name ?? null;
  const classes = ["alert", `alert--${kind.tone}`];
  if (acknowledged) classes.push("alert--acked");
  if (state.freshAlertIds.has(alert.id)) classes.push("alert--fresh");
  const about = `${kind.label}${name ? ` for ${name}` : ""}`;

  return h(
    "li",
    { className: classes.join(" ") },
    h("span", { className: "alert__icon", "aria-hidden": "true" }, icon(kind.icon, { size: 20 })),
    h(
      "div",
      { className: "alert__content" },
      h(
        "div",
        { className: "alert__title" },
        h("strong", {}, kind.label),
        name ? h("span", { className: "alert__pet" }, name) : null,
      ),
      h("p", { className: "alert__message" }, alert.message),
      h(
        "span",
        { className: "alert__meta", title: fmt.formatTime(alert.recorded_at) },
        acknowledged ? `${fmt.formatAgo(alert.recorded_at)} · Acknowledged` : fmt.formatAgo(alert.recorded_at),
      ),
      h(
        "div",
        { className: "alert__actions" },
        h(
          "button",
          {
            type: "button",
            className: "btn btn--soft",
            "aria-label": `Show on map: ${about}`,
            onclick: () => focusAlert(alert),
          },
          icon("pin", { size: 16 }),
          "Show on map",
        ),
        acknowledged
          ? null
          : h(
              "button",
              {
                type: "button",
                className: "btn alert__ack",
                "aria-label": `Acknowledge: ${about}`,
                disabled: state.ackPending.has(alert.id),
                onclick: () => acknowledge(alert),
              },
              icon("check", { size: 16 }),
              "Ack",
            ),
      ),
    ),
  );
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

/** "Show on map": the live map at the alert's position, with the pet's card. */
function focusAlert(alert) {
  const view = state.views.get(alert.device_id);
  closeOverlays();
  if (state.mode === "history") setMode("live", { focus: false });
  showView("map", { fit: false });
  if (view) openMapCard(alert.device_id);
  setFollow(false);
  if (hasLocation(alert)) {
    const latlng = [alert.latitude, alert.longitude];
    map.setView(latlng, Math.max(map.getZoom(), ALERT_ZOOM));
    state.viewInitialized = true;
    pulseAt(latlng, alertKind(alert).color);
  } else if (view) {
    focusView(view);
  }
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

    // Oldest first, so that a pet keeps its color when others are added or
    // pinned as favorites (the API lists favorites, then the newest, first).
    loaded.sort((a, b) => (a && b ? byNewest(b.device, a.device) : 0));
    for (const entry of loaded) {
      if (!entry) continue;
      const view = createView(entry.device);
      addView(view);
      for (const zone of entry.zones) addZone(view, zone);
      for (const point of entry.points) addTrailPoint(view, point);
      if (entry.latest) {
        addTrailPoint(view, entry.latest);
        view.latest = entry.latest;
        recomputeLocalStatuses(view);
        setLatest(view, entry.latest);
      }
      for (const alert of entry.alerts) insertAlert(alert, { fresh: false });
    }
    if (communityPets) community.replaceAll(communityPets.pets ?? []);

    const buffered = state.buffered;
    state.buffered = [];
    state.loading = false;
    for (const message of buffered) applyEvent(message);

    state.snapshotLoaded = true;
    reconcileAfterSnapshot();
    renderPets();
    renderAlerts();
    ensureSelection();
    renderLiveChip();
    if (!state.viewInitialized && state.mode === "live") fitInitialView();
  } catch (error) {
    if (generation !== state.snapshotGeneration) return;
    // An expired session is handled by the 401 hook (back to the sign-in screen).
    if (error.status === 401) return;
    showToast(`Could not load your pets (${error.message}). Retrying...`, { tone: "danger" });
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
  if (!mapVisible()) return;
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
  else {
    // Clear of the floating controls at the top.
    map.fitBounds(bounds, { paddingTopLeft: [48, 120], paddingBottomRight: [48, 56], maxZoom: FIX_ZOOM });
  }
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
  if (state.sheetId !== null && !state.views.has(state.sheetId)) closeSheet({ restoreFocus: false });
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

/**
 * Sharing, the lost report, the favorite flag or a ring request changed, here
 * or in another tab: `device_updated`.
 */
function onDeviceUpdated(device) {
  if (!device || typeof device.id !== "string") return;
  const view = state.views.get(device.id);
  if (!view) return;
  const { config, ...rest } = sanitizeDevice(device);
  const wasFavorite = isFavorite(view);
  view.device = { ...view.device, ...rest };
  trackRing(view.device, { live: true });
  if (isFavorite(view) !== wasFavorite) renderPets();
  renderLostChange(view.device.id);
  // Configuration changes are versioned; never roll back to an older one.
  if (config) applyConfig(withDeviceId(config, device.id));
}

function onCommunityPetUpdated(pet) {
  const result = community.upsert(pet);
  if (!result) return;
  if (pet.is_lost === true && result.previous?.is_lost !== true) announceLostPet(pet);
  // Opened before any pet had a fix: show the first community pet that moves.
  if (state.snapshotLoaded && !state.viewInitialized && state.mode === "live" && mapVisible()) {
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
  addView(view);
  renderPets();
  ensureSelection();
  renderLiveChip();
}

function onDeviceDeleted(deviceId) {
  const view = state.views.get(deviceId);
  if (!view) return;
  if (zoneEditor.deviceId === deviceId) zoneEditor.close();
  if (state.mode === "history" && historyExplorer.deviceId === deviceId) setMode("live", { focus: false });
  if (state.sheetId === deviceId) closeSheet({ restoreFocus: false });
  removeView(view);
  state.rings.delete(deviceId);
  removeAlertsFor(deviceId);
  renderPets();
  renderAlerts();
  ensureSelection();
  renderLiveChip();
}

function onSafeZoneCreated(zone) {
  const view = zone ? state.views.get(zone.device_id) : null;
  if (!view || !addZone(view, zone)) return;
  renderPet(view);
  renderZoneRows(view);
  // Opened before the simulator ran: show the new zone straight away.
  if (!state.viewInitialized && mapVisible()) {
    map.fitBounds(view.zones.get(zone.id).layer.getBounds(), { padding: [40, 40], maxZoom: FIX_ZOOM });
    state.viewInitialized = true;
  }
}

function onSafeZoneUpdated(zone) {
  const view = zone ? state.views.get(zone.device_id) : null;
  if (!view) return;
  updateZone(view, zone);
  renderPet(view);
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
  renderPet(view);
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
    if (state.mode === "live" && mapVisible()) {
      if (!state.viewInitialized) {
        map.setView(latlng, FIX_ZOOM);
        state.viewInitialized = true;
      } else if (isFollowed(view)) {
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
  else boot();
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

// Views: My Pets, Map, Lost & Found and Alerts ------------------------------------------------------------------

/** The view that opens first on this browser. */
function startScreen() {
  try {
    const stored = localStorage.getItem(START_SCREEN_KEY);
    return START_SCREENS.includes(stored) ? stored : "pets";
  } catch {
    return "pets";
  }
}

function renderStartScreen(value = startScreen()) {
  for (const button of ui.startScreenButtons) {
    button.setAttribute("aria-pressed", String(button.dataset.startScreen === value));
  }
}

for (const button of ui.startScreenButtons) {
  button.addEventListener("click", () => {
    const value = button.dataset.startScreen;
    try {
      localStorage.setItem(START_SCREEN_KEY, value);
    } catch {
      showToast("This browser does not allow saving preferences here.", { tone: "warning" });
      return;
    }
    renderStartScreen(value);
  });
}

function renderTitle() {
  const unread = unreadLabel();
  document.title = `${unread ? `(${unread}) ` : ""}${APP_NAME} · ${VIEW_LABELS[state.view]}`;
}

/**
 * Switch the main view. The map has no size while it is hidden, so showing it
 * remeasures it; `fit: false` skips the first overview when the caller moves
 * the camera itself.
 */
function showView(name, { fit = true } = {}) {
  const previous = state.view;
  const hidesFocus = ui.panels.some(
    (panel) => panel.dataset.viewPanel !== name && panel.contains(document.activeElement),
  );
  state.view = name;
  ui.app.dataset.view = name;
  for (const panel of ui.panels) panel.hidden = panel.dataset.viewPanel !== name;
  for (const button of ui.navButtons) {
    if (button.dataset.nav === name) button.setAttribute("aria-current", "page");
    else button.removeAttribute("aria-current");
  }
  renderTitle();
  lostFound.setVisible(name === "community");
  if (name === "map") {
    // Now, so that camera moves right after this call use the real size, and
    // again once the browser has laid the page out.
    map.invalidateSize({ animate: false });
    requestAnimationFrame(() => map.invalidateSize());
    if (previous !== "map") {
      historyExplorer.onMapShown();
      if (fit) resumeCamera();
    }
  } else if (previous === "map") {
    historyExplorer.pause();
  }
  // The button that switched views may be gone with the old one.
  if (hidesFocus) {
    const target = { pets: ui.petsTitle, map: ui.mapBack, community: lostFound.title, alerts: ui.alertsTitle }[name];
    target.focus({ preventScroll: true });
  }
}

/** Coming back to the live map: the first overview, or the pet being followed. */
function resumeCamera() {
  if (state.mode !== "live" || !state.snapshotLoaded) return;
  const view = selectedView();
  if (!state.viewInitialized) fitInitialView();
  else if (isFollowed(view) && view.latest) {
    map.setView([view.latest.latitude, view.latest.longitude], map.getZoom(), { animate: false });
  }
}

for (const button of ui.navButtons) button.addEventListener("click", () => showView(button.dataset.nav));

// Overlays: the account panel and the pet sheet --------------------------------------------------------------------

/**
 * The app cannot be reached behind an overlay or the sign-in screen, nor
 * before it is known whether there is a session.
 */
function syncInert() {
  ui.app.inert =
    ui.app.dataset.session === "unknown" || auth.isShown() || state.accountOpen || state.sheetId !== null;
}

function openAccountPanel() {
  state.accountOpen = true;
  ui.accountPanel.hidden = false;
  ui.accountButton.setAttribute("aria-expanded", "true");
  syncInert();
  ui.accountClose.focus({ preventScroll: true });
}

function closeAccountPanel({ restoreFocus = true } = {}) {
  if (!state.accountOpen) return;
  state.accountOpen = false;
  ui.accountPanel.hidden = true;
  ui.accountButton.setAttribute("aria-expanded", "false");
  syncInert();
  if (restoreFocus) ui.accountButton.focus({ preventScroll: true });
}

function closeOverlays() {
  closeAccountPanel({ restoreFocus: false });
  closeSheet({ restoreFocus: false });
}

ui.accountButton.addEventListener("click", openAccountPanel);
ui.accountClose.addEventListener("click", () => closeAccountPanel());
ui.accountBackdrop.addEventListener("click", () => closeAccountPanel());

/** The account button in the top bar mirrors the avatar auth.js renders in the panel. */
function renderAccount() {
  auth.renderAccount(state.owner, { demoMode: state.demoMode });
  ui.accountButton.hidden = !state.owner;
  ui.signIn.hidden = Boolean(state.owner);
  ui.accountButtonAvatar.textContent = ui.accountAvatar.textContent;
  ui.accountButtonAvatar.style.background = ui.accountAvatar.style.background;
}

// Keyboard --------------------------------------------------------------------------------------------------------

document.addEventListener("keydown", (event) => {
  if (event.key !== "Escape" || document.querySelector("dialog[open]")) return;
  if (auth.isShown()) hideSignIn();
  else if (state.accountOpen) closeAccountPanel();
  else if (state.sheetId !== null) closeSheet();
  else if (zoneEditor.isActive() && mapVisible()) zoneEditor.close();
  else if (!lostFound.back()) return;
  event.preventDefault();
});

// Toasts -------------------------------------------------------------------------------------------------------------

let toastTimer = null;

/**
 * Show a short message over the app.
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
    renderAccount();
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

/** Show the sign-in screen over the public view, which is inert meanwhile. */
function showSignIn(message = null) {
  auth.show({ message });
  syncInert();
}

/** Go on without an account. */
function hideSignIn() {
  auth.hide();
  syncInert();
  rememberIntent(null);
  ui.signIn.focus({ preventScroll: true });
}

ui.signIn.addEventListener("click", () => showSignIn());
ui.authClose.addEventListener("click", hideSignIn);

/** Keep what a visitor was doing (`"lost"`) across a sign-in that leaves the page. */
function rememberIntent(action) {
  try {
    if (action) sessionStorage.setItem(AFTER_SIGN_IN_KEY, action);
    else sessionStorage.removeItem(AFTER_SIGN_IN_KEY);
  } catch {
    // They land on their start screen instead.
  }
}

function signInFor(action) {
  rememberIntent(action);
  showSignIn();
}

/** What a link, or the visitor before signing in, asked the Lost & Found for. */
let pendingIntent = null;

function takeIntent() {
  let stored = null;
  try {
    stored = sessionStorage.getItem(AFTER_SIGN_IN_KEY);
  } catch {
    // Nothing was kept.
  }
  rememberIntent(null);
  const intent = pendingIntent ?? (stored === "lost" ? { action: "lost", report: null } : null);
  pendingIntent = null;
  return intent;
}

/** Without a session: the public Lost & Found, and nothing of the rest of the app. */
function enterGuest() {
  const entering = ui.app.dataset.session !== "guest";
  ui.app.dataset.session = "guest";
  renderAccount();
  syncInert();
  if (!entering) return;
  setConnection("connecting", "Connecting...");
  showView("community");
  lostFound.onSessionChange();
  if (pendingIntent) {
    const intent = pendingIntent;
    pendingIntent = null;
    lostFound.run(intent);
  }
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
  ui.app.dataset.session = "owner";
  auth.hide();
  syncInert();
  renderAccount();
  renderPets();
  const intent = takeIntent();
  showView(intent ? "community" : startScreen());
  lostFound.onSessionChange();
  ui.handleDetails.open = false;
  renderHandle({ reset: true });
  if (state.demoMode) auth.loadDemoAccounts();
  setConnection("connecting", "Connecting...");
  connect();
  if (intent) lostFound.run(intent);
}

/**
 * Forget everything about the current owner: close the socket (and cancel
 * reconnects), then clear own pets, trails, zones, alerts, the detail sheet,
 * history, open dialogs, the browser's position and every community pet.
 */
function endSession() {
  state.owner = null;
  state.demoMode = false;
  state.sessionGeneration++;
  closeSocket();
  clearTimeout(resyncTimer);

  closeOverlays();
  zoneEditor.close();
  if (state.mode === "history") setMode("live", { focus: false });
  for (const dialog of document.querySelectorAll("dialog[open]")) dialog.close();
  map.closePopup();
  ui.toast.hidden = true;

  state.snapshotGeneration++;
  state.loading = false;
  state.buffered = [];
  state.snapshotLoaded = false;
  state.viewInitialized = false;
  for (const view of [...state.views.values()]) removeView(view);
  state.selectedId = null;
  state.mapCardOpen = false;
  state.pendingFavorites.clear();
  state.rings.clear();
  state.quietModes.clear();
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
  nearby.disable();

  renderPets();
  renderAlerts();
  renderSelected();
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
  enterGuest();
  showToast("You are signed out.");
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
    enterGuest();
    showSignIn(`Could not switch to ${name}: ${error.message}`);
  } finally {
    state.switching = false;
    auth.setAccountBusy(false);
  }
}

let sessionCheck = null;

/**
 * Confirm with `GET /auth/me` that the current session is still valid, and
 * go back to the public view and the sign-in screen if it is not. A single
 * stray 401 (say, a request of the previous session answered after a user
 * switch) must not end the new session, hence the check.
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
  enterGuest();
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

/** Resume the session of the current cookie, or show the public Lost & Found. */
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
    enterGuest();
    if (error.status !== 401) {
      // Nobody knows yet whether there is a session: keep asking.
      setConnection("disconnected", "Offline", `Cannot reach the server (${error.message}). Retrying...`);
      bootTimer = setTimeout(boot, SESSION_RETRY_MS);
    } else if (pendingAuthError) {
      showSignIn(pendingAuthError);
      pendingAuthError = null;
    }
  }
}

// Start ----------------------------------------------------------------------------------------------------------------

// Keep "x s ago" labels, connection states and lost report countdowns fresh.
setInterval(() => {
  refreshTimes();
  community.refreshTimes();
}, 5000);

pendingIntent = consumeIntent();
ui.app.dataset.session = "unknown";
syncInert();
renderStartScreen();
showView(pendingIntent ? "community" : startScreen());
renderNotifyToggle();
renderPets();
renderAlerts();
renderSelected();
boot();
