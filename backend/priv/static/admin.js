// internet-of-dogs platform admin console (`/admin`).
//
// Plain browser ES module with no build step, served by the backend at
// `/admin` and `/static/admin.js`. The page starts with `GET /api/v1/auth/me`:
// without a session it shows a sign-in card (Sign in with Google / Apple,
// coming back to `/admin`, plus one-click demo admin logins in DEMO_MODE), and
// a signed-in owner who is not a platform admin gets a 403 card. Admins get the console: platform KPIs, a fleet map, members, pets and
// collars, the cell towers collars reported, the delivery outbox, the public
// lost and found reports and the audit log, with a slide-over drawer for
// member, device and cell details and the five audited support actions.
//
// Every request goes to `/api/v1/admin/*`, which checks the admin role on
// the server; this page only decides what to show. A 401 at any point (the
// session expired or was revoked) returns to the sign-in card, and a 403
// (demoted meanwhile) to the 403 card.
//
// Security: strings from the API are only ever rendered as text, through the
// `h` helper (text nodes) and `textContent`, or handed to Leaflet as DOM
// nodes. Nothing from the API is parsed as markup.

import { AdminApiError, adminApi as api } from "./admin-api.js";
import { consumeAuthError, createOAuthButtons, providersErrorMessage } from "./auth.js";
import { copyText, h, hydrateIcons, icon, oauthIcon } from "./dom.js";
import * as fmt from "./format.js";

const OSM_TILES = "https://tile.openstreetmap.org/{z}/{x}/{y}.png";
// Static, trusted markup required by the OpenStreetMap tile usage policy.
const OSM_ATTRIBUTION = '&copy; <a href="https://www.openstreetmap.org/copyright">OpenStreetMap</a> contributors';

const PAGE_SIZE = 25;
/** The admin API's largest page; the fleet map pages through up to MAP_MAX devices. */
const MAP_PAGE_SIZE = 200;
const MAP_MAX_DEVICES = 1000;
const MAP_MAX_CELLS = 1000;
const AUTO_REFRESH_MS = 15_000;
const STATUS_TICK_MS = 5_000;
const SEARCH_DEBOUNCE_MS = 300;
const FOCUS_ZOOM = 16;
/** A cell seen from a single spot still shows the streets around it. */
const CELL_MAX_ZOOM = 15;
/** The smallest coverage circle drawn: a single fix has no spread of its own. */
const CELL_MIN_RADIUS_M = 150;
const TABS = ["map", "members", "pets", "cells", "deliveries", "reports", "audit"];

const COLORS = {
  lost: "#dc2626",
  online: "#16a34a",
  stale: "#f59e0b",
  offline: "#64748b",
  never_seen: "#94a3b8",
};
/** RSRP quality of a cell: `signalLevel` picks one (legend in admin.html). */
const SIGNAL = {
  strong: { label: "Strong signal", color: "#16a34a", tone: "online" },
  fair: { label: "Fair signal", color: "#f59e0b", tone: "stale" },
  weak: { label: "Weak signal", color: "#dc2626", tone: "lost" },
  none: { label: "RSRP not reported", color: "#64748b", tone: "muted" },
};
const AVATAR_COLORS = ["#2563eb", "#9333ea", "#db2777", "#ea580c", "#0891b2", "#4f46e5", "#ca8a04", "#0d9488"];

const STATUS_LABEL = { online: "Online", stale: "Stale", offline: "Offline", never_seen: "Never seen" };
const TIER_LABEL = { normal: "Normal", low: "Low", critical: "Critical" };
const MODE_LABEL = { normal: "Normal", live: "Live", eco: "Eco" };
const VISIBILITY_LABEL = { community: "Community", lost_only: "Lost only", private: "Private" };
const CHANNEL_LABEL = { webhook: "Webhook", web_push: "Web Push", mobile_push: "Mobile push" };
const DELIVERY_LABEL = { pending: "Pending", delivered: "Delivered", dead_letter: "Dead letter" };
const ALERT_LABEL = {
  exited_safe_zone: "Left safe zone",
  entered_safe_zone: "Back in safe zone",
  low_battery: "Low battery",
  critical_battery: "Critical battery",
};
const RAT_LABEL = { lte_cat_m: "LTE-M", nb_iot: "NB-IoT", lte: "LTE", gsm: "GSM" };
const REPORT_KIND_LABEL = { lost: "Lost dog", found: "Found dog" };
const REPORT_STATUS_LABEL = { active: "Active", reunited: "Reunited", expired: "Expired", removed: "Removed" };
const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;
const ACTION_LABEL = {
  owner_role_changed: "Role changed",
  owner_sessions_revoked: "Sessions revoked",
  device_lost_cleared: "Lost report cleared",
  delivery_retried: "Delivery retried",
  community_report_removed: "Community report removed",
};
const ACTION_TONE = {
  owner_role_changed: "admin",
  owner_sessions_revoked: "warning",
  device_lost_cleared: "online",
  delivery_retried: "info",
  community_report_removed: "warning",
};

const $ = (id) => document.getElementById(id);

const ui = {
  boot: $("boot"),
  skipLink: document.querySelector(".skip-link"),
  // Gate
  gate: $("gate"),
  gateLead: $("gate-lead"),
  gateSignin: $("gate-signin"),
  gateError: $("gate-error"),
  gateProviders: $("gate-providers"),
  gateProvidersEmpty: $("gate-providers-empty"),
  gateDemo: $("gate-demo"),
  gateDemoList: $("gate-demo-list"),
  gateDemoEmpty: $("gate-demo-empty"),
  gateDemoCommand: $("gate-demo-command"),
  gateDemoCopy: $("gate-demo-copy"),
  gateForbidden: $("gate-forbidden"),
  gateFooter: $("gate-footer"),
  gateWho: $("gate-who"),
  gateSignout: $("gate-signout"),
  // Shell
  shell: $("shell"),
  status: $("status"),
  statusLabel: $("status-label"),
  autoRefresh: $("auto-refresh"),
  refresh: $("refresh"),
  whoAvatar: $("who-avatar"),
  whoName: $("who-name"),
  whoEmail: $("who-email"),
  signOut: $("sign-out"),
  kpis: $("kpis"),
  tabs: [...document.querySelectorAll(".admin-tab")],
  tabCounts: {
    members: $("tab-members-count"),
    pets: $("tab-pets-count"),
    cells: $("tab-cells-count"),
    deliveries: $("tab-deliveries-count"),
  },
  panels: Object.fromEntries(TABS.map((tab) => [tab, $(`panel-${tab}`)])),
  // Fleet map
  mapFilters: $("map-filters"),
  mapNote: $("map-note"),
  mapFit: $("map-fit"),
  fleetMap: $("fleet-map"),
  // Members
  membersForm: $("members-filters"),
  membersQ: $("members-q"),
  membersRole: $("members-role"),
  membersTable: $("members-table"),
  membersPager: $("members-pager"),
  // Pets
  petsForm: $("pets-filters"),
  petsQ: $("pets-q"),
  petsStatus: $("pets-status"),
  petsBattery: $("pets-battery"),
  petsLost: $("pets-lost"),
  petsTable: $("pets-table"),
  petsPager: $("pets-pager"),
  // Cell towers
  cellsSummary: $("cells-summary"),
  cellsForm: $("cells-filters"),
  cellsQ: $("cells-q"),
  cellsRat: $("cells-rat"),
  cellsNote: $("cells-note"),
  cellsFit: $("cells-fit"),
  cellsMap: $("cells-map"),
  cellsTable: $("cells-table"),
  cellsPager: $("cells-pager"),
  // Deliveries
  deliveriesForm: $("deliveries-filters"),
  deliveriesStatus: $("deliveries-status"),
  deliveriesChannel: $("deliveries-channel"),
  deliveriesTable: $("deliveries-table"),
  deliveriesPager: $("deliveries-pager"),
  // Community reports
  reportsStatus: $("reports-status"),
  reportsFlagged: $("reports-flagged"),
  reportsTable: $("reports-table"),
  reportsPager: $("reports-pager"),
  // Audit
  auditForm: $("audit-filters"),
  auditAction: $("audit-action"),
  auditTable: $("audit-table"),
  auditPager: $("audit-pager"),
  // Drawer
  drawer: $("drawer"),
  drawerBackdrop: $("drawer-backdrop"),
  drawerBack: $("drawer-back"),
  drawerClose: $("drawer-close"),
  drawerKicker: $("drawer-kicker"),
  drawerTitle: $("drawer-title"),
  drawerSub: $("drawer-sub"),
  drawerBody: $("drawer-body"),
  // Confirmation and toast
  confirmDialog: $("confirm-dialog"),
  confirmTitle: $("confirm-title"),
  confirmMessage: $("confirm-message"),
  confirmWarning: $("confirm-warning"),
  confirmWarningText: $("confirm-warning-text"),
  confirmOk: $("confirm-ok"),
  confirmCancel: $("confirm-cancel"),
  toast: $("toast"),
};

const state = {
  /** "boot" | "signin" | "forbidden" | "shell" */
  phase: "boot",
  me: null,
  gateBusy: false,
  /** Email of the demo admin being signed in to, while it runs. */
  gateBusyEmail: null,
  /** The sign-in card's message (an OAuth callback error, an ended session...). */
  gateMessage: null,
  /** Why the sign-in options could not be loaded, while that lasts. */
  gateProvidersError: null,
  /** Move focus into the card once its first control is rendered. */
  gateFocusPending: false,
  /** null: not in demo mode (or not loaded); otherwise the demo admin accounts. */
  demoAdmins: null,
  demoRequest: 0,
  overview: null,
  tab: "map",
  autoRefresh: true,
  refreshing: false,
  lastUpdated: null,
  lastError: null,
  refreshTimer: null,
  statusTimer: null,
  members: { q: "", role: "", offset: 0, data: null, request: 0 },
  pets: { q: "", status: "", battery: "", lost: false, offset: 0, data: null, request: 0 },
  /** `located`: the matching cells with a centroid, for the map (null until loaded). */
  cells: { q: "", rat: "", offset: 0, data: null, request: 0, located: null, fitted: false, mapRequest: 0 },
  deliveries: { status: "dead_letter", channel: "", offset: 0, data: null, request: 0 },
  reports: { status: "active", flagged: false, offset: 0, data: null, request: 0 },
  audit: { action: "", offset: 0, data: null, request: 0 },
  fleet: { filter: "all", devices: [], total: 0, loaded: false, fitted: false, request: 0 },
  /**
   * Drawer views, newest last: `{type: "owner" | "device", id}` or
   * `{type: "cell", rat, mcc, mnc, tac, cell_id}`.
   */
  drawer: { stack: [], request: 0, opener: null, busy: false },
};

hydrateIcons();

// Small helpers ---------------------------------------------------------------------------

const count = (n) => (Number.isFinite(n) ? n.toLocaleString("en-US") : "—");
const plural = (n, one, many = `${one}s`) => `${count(n)} ${n === 1 ? one : many}`;
const formatDate = (iso) => (iso ? fmt.formatTime(iso).slice(0, 10) : "—");
const shortId = (id) => (typeof id === "string" ? id.slice(0, 8) : "—");

function initial(name) {
  const first = String(name ?? "")
    .trim()
    .codePointAt(0);
  return first ? String.fromCodePoint(first).toUpperCase() : "?";
}

function avatarColor(name) {
  let hash = 0;
  for (const char of String(name)) hash = (hash * 31 + char.codePointAt(0)) >>> 0;
  return AVATAR_COLORS[hash % AVATAR_COLORS.length];
}

function avatar(name, className = "account-bar__avatar") {
  return h("span", { className, style: { background: avatarColor(name) }, "aria-hidden": "true" }, initial(name));
}

/** A status pill. `tone` picks the color (see admin.css `.pill--*`). */
function pill(text, tone = "muted", { title, iconName } = {}) {
  return h("span", { className: `pill pill--${tone}`, title }, iconName ? icon(iconName, { size: 12 }) : null, text);
}

const statusPill = (status) => pill(STATUS_LABEL[status] ?? String(status), status === "never_seen" ? "muted" : status);
const tierPill = (tier) => pill(TIER_LABEL[tier] ?? String(tier), tier === "normal" ? "muted" : tier);
const rolePill = (role) => (role === "admin" ? pill("Admin", "admin", { iconName: "shield" }) : pill("Owner", "muted"));
const lostPill = () => pill("Lost", "lost", { iconName: "siren" });
const deliveryPill = (status) =>
  pill(
    DELIVERY_LABEL[status] ?? String(status),
    { pending: "stale", delivered: "online", dead_letter: "lost" }[status],
  );

function timeCell(iso, { never = "—" } = {}) {
  if (!iso) return h("span", { className: "muted-text" }, never);
  return h("time", { dateTime: iso, title: fmt.formatTime(iso) }, fmt.formatAgo(iso));
}

/** Two stacked lines: a primary label and a muted second line. */
function stack(primary, secondary, { mono = false } = {}) {
  return h(
    "div",
    { className: "cell-stack" },
    h("span", { className: "cell-stack__main" }, primary),
    secondary ? h("span", { className: `cell-stack__sub${mono ? " mono" : ""}` }, secondary) : null,
  );
}

/** A text button that opens a detail drawer (keeps table rows keyboard-accessible). */
function linkButton(label, onClick, { title } = {}) {
  return h(
    "button",
    {
      type: "button",
      className: "link-btn",
      title,
      onclick: (event) => {
        event.stopPropagation();
        onClick();
      },
    },
    label,
  );
}

function ownerLabel(owner) {
  return owner ? stack(owner.display_name, owner.email) : stack("Unassigned", "legacy collar, no owner");
}

function visibilityLabel(device) {
  const label = VISIBILITY_LABEL[device.map_visibility] ?? String(device.map_visibility);
  if (device.map_visibility === "private") return stack(label, "never on the map");
  return stack(label, device.approximate_location ? "~150 m" : "exact");
}

function describeError(error) {
  return error instanceof AdminApiError || error instanceof Error ? error.message : String(error);
}

// Toast and confirmation -----------------------------------------------------------------

let toastTimer = null;

function showToast(text, { tone = "info" } = {}) {
  ui.toast.replaceChildren(
    h("span", { className: "toast__text" }, text),
    h(
      "button",
      { type: "button", className: "toast__close", "aria-label": "Dismiss", onclick: () => (ui.toast.hidden = true) },
      icon("x", { size: 14 }),
    ),
  );
  ui.toast.dataset.tone = tone;
  ui.toast.hidden = false;
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => (ui.toast.hidden = true), tone === "info" || tone === "success" ? 5000 : 8000);
}

/** Resolve true when the operator confirms. `warning` adds a highlighted note. */
function confirmAction({ title, message, confirmLabel, tone = "danger", warning = null }) {
  const dialog = ui.confirmDialog;
  if (dialog.open) return Promise.resolve(false);
  ui.confirmTitle.textContent = title;
  ui.confirmMessage.textContent = message;
  ui.confirmWarningText.textContent = warning ?? "";
  ui.confirmWarning.hidden = !warning;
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

// Phases: sign-in, 403, console ------------------------------------------------------------

function setPhase(phase) {
  state.phase = phase;
  ui.boot.hidden = phase !== "boot";
  ui.gate.hidden = phase !== "signin" && phase !== "forbidden";
  ui.gateSignin.hidden = phase !== "signin";
  ui.gateForbidden.hidden = phase !== "forbidden";
  // The 403 card has its own "Back to live map" button.
  ui.gateFooter.hidden = phase === "forbidden";
  ui.shell.hidden = phase !== "shell";
  ui.skipLink.hidden = phase !== "shell";
  if (phase !== "shell") leaveShell();
  if (phase !== "signin") {
    oauth.stop();
    state.gateFocusPending = false;
  }
}

/**
 * Show the sign-in card with an optional message. Idempotent: when it is
 * already shown only the message changes, and the sign-in options reload.
 */
function showSignIn({ message = null } = {}) {
  const wasShown = state.phase === "signin";
  setPhase("signin");
  ui.gateLead.textContent = "Fleet-wide operations console. Sign in with the Google or Apple account of a platform admin.";
  setGateError(message);
  if (!wasShown) {
    state.gateBusyEmail = null;
    setGateBusy(false);
    state.gateFocusPending = true;
  }
  oauth.refresh();
  loadDemoAdmins();
}

function showForbidden(owner) {
  state.me = owner;
  setPhase("forbidden");
  ui.gateLead.textContent = "This console is only for platform operators.";
  ui.gateWho.textContent = owner ? `${owner.display_name} (${owner.email})` : "an owner account";
  ui.gateForbidden.querySelector("a.btn")?.focus({ preventScroll: true });
}

function enter(owner) {
  state.me = owner;
  if (owner?.role !== "admin") {
    showForbidden(owner);
    return;
  }
  setPhase("shell");
  ui.whoName.textContent = owner.display_name;
  ui.whoEmail.textContent = owner.email;
  ui.whoAvatar.textContent = initial(owner.display_name);
  ui.whoAvatar.style.background = avatarColor(owner.display_name);
  document.title = "Internet of Dogs · Platform Admin";
  const fromHash = location.hash.slice(1);
  selectTab(TABS.includes(fromHash) ? fromHash : state.tab, { load: false });
  refreshAll();
  scheduleAutoRefresh();
  clearInterval(state.statusTimer);
  state.statusTimer = setInterval(renderStatus, STATUS_TICK_MS);
}

/** Stop timers and close overlays; the cached data stays for a re-entry. */
function leaveShell() {
  clearInterval(state.refreshTimer);
  clearInterval(state.statusTimer);
  state.refreshTimer = null;
  state.statusTimer = null;
  if (!ui.drawer.hidden) closeDrawer({ restoreFocus: false });
  if (ui.confirmDialog.open) ui.confirmDialog.close("cancel");
}

/**
 * The session ended (401) or the admin role was removed (403): leave the
 * console. Returns true when `error` was one of those, so callers stop.
 */
function handleAccessError(error) {
  if (!(error instanceof AdminApiError)) return false;
  if (error.unauthenticated) {
    if (state.phase === "shell" || state.phase === "forbidden") {
      showSignIn({ message: "Your session ended (expired, signed out or revoked). Sign in again." });
    }
    return true;
  }
  if (error.forbidden && error.message === "Admin access required") {
    if (state.phase === "shell") {
      const owner = state.me ? { ...state.me, role: "owner" } : null;
      showForbidden(owner);
      showToast("This account is no longer a platform admin.", { tone: "warning" });
    }
    return true;
  }
  return false;
}

async function boot() {
  setPhase("boot");
  // A failed Google / Apple sign-in comes back as `?auth_error=<code>`: take
  // it out of the address bar right away, signed in or not.
  const authError = consumeAuthError();
  try {
    const me = await api.me();
    enter(me.owner);
    if (authError) {
      // A failed attempt to sign in again: the existing session is still valid.
      showToast(`${authError} You are still signed in as ${me.owner.display_name}.`, { tone: "warning" });
    }
  } catch (error) {
    if (error instanceof AdminApiError && error.unauthenticated) {
      showSignIn({ message: authError });
    } else {
      const message = `Could not check your session: ${describeError(error)}`;
      showSignIn({ message: authError ? `${authError} ${message}` : message });
    }
  }
}

// Sign-in card ---------------------------------------------------------------------------

/** One banner: the card's message first, else a provider list failure. */
function renderGateError() {
  const text = state.gateMessage ?? state.gateProvidersError;
  ui.gateError.textContent = text ?? "";
  ui.gateError.hidden = !text;
}

function setGateError(message) {
  state.gateMessage = message ?? null;
  renderGateError();
}

function focusGate() {
  if (!state.gateFocusPending || state.phase !== "signin") return;
  const target = oauth.first() ?? ui.gateDemoList.querySelector("button:not(:disabled)");
  if (!target) return;
  state.gateFocusPending = false;
  target.focus({ preventScroll: true });
}

/** Sign in with Google / Apple, coming back to this console. */
const oauth = createOAuthButtons({
  container: ui.gateProviders,
  emptyNote: ui.gateProvidersEmpty,
  returnTo: "/admin",
  load: () => api.providers(),
  onError: (error) => {
    state.gateProvidersError = error ? providersErrorMessage(error) : null;
    renderGateError();
  },
  onRender: () => focusGate(),
});

/** Disable every sign-in control while a demo login runs. */
function setGateBusy(busy) {
  state.gateBusy = busy;
  ui.gate.setAttribute("aria-busy", String(busy));
  oauth.setBusy(busy);
  renderDemoAdmins();
}

/** One click on a demo admin: `POST /api/v1/auth/demo-login`, no password. */
async function demoSignIn(account) {
  if (state.gateBusy) return;
  setGateError(null);
  state.gateBusyEmail = account.email;
  setGateBusy(true);
  let session = null;
  let failure = null;
  try {
    session = await api.demoLogin(account.email);
  } catch (error) {
    failure = error;
  }
  state.gateBusyEmail = null;
  setGateBusy(false);
  if (session) {
    enter(session.owner);
    return;
  }
  if (failure.status === 404) {
    // The account was deleted, or demo mode was turned off: refresh the list.
    loadDemoAdmins();
    setGateError(
      failure.message === "Demo account not found"
        ? `${account.display_name}'s demo account no longer exists. Re-run the community simulator with --with-admin.`
        : "Demo mode is off on this server: sign in with Google or Apple.",
    );
  } else {
    setGateError(`Could not sign in as ${account.display_name}: ${describeError(failure)}`);
  }
}

/** List the demo admin accounts (DEMO_MODE only) as one-click logins. */
async function loadDemoAdmins() {
  const request = ++state.demoRequest;
  let accounts = null;
  try {
    const data = await api.demoAccounts();
    if (data?.demo_mode === true && Array.isArray(data.accounts)) accounts = data.accounts;
  } catch {
    // 404 outside demo mode, or the server is unreachable: no demo section.
    accounts = null;
  }
  if (request !== state.demoRequest || state.phase !== "signin") return;
  state.demoAdmins =
    accounts === null
      ? null
      : accounts.filter(
          (account) =>
            account?.role === "admin" && typeof account.email === "string" && typeof account.display_name === "string",
        );
  renderDemoAdmins();
  focusGate();
}

function renderDemoAdmins() {
  const admins = state.demoAdmins;
  ui.gateDemo.hidden = admins === null;
  if (admins === null) {
    ui.gateDemoList.replaceChildren();
    return;
  }
  ui.gateDemoEmpty.hidden = admins.length > 0;
  ui.gateDemoList.hidden = admins.length === 0;
  ui.gateDemoList.replaceChildren(
    ...admins.map((account) => {
      const signingIn = state.gateBusyEmail === account.email;
      return h(
        "button",
        {
          type: "button",
          className: "demo-account demo-account--admin",
          disabled: state.gateBusy,
          "aria-busy": signingIn ? "true" : null,
          title: `Sign in as ${account.email}`,
          "aria-label": `Sign in as ${account.display_name}, platform admin`,
          onclick: () => demoSignIn(account),
        },
        avatar(account.display_name, "demo-account__avatar"),
        h("span", { className: "demo-account__name" }, account.display_name),
        signingIn
          ? h("span", { className: "demo-account__meta" }, "Signing in...")
          : h("span", { className: "demo-account__badge" }, icon("shield", { size: 12 }), "Admin"),
      );
    }),
  );
}

ui.gateDemoCopy.addEventListener("click", async () => {
  const copied = await copyText(ui.gateDemoCommand.textContent);
  if (copied) {
    ui.gateDemoCopy.replaceChildren(icon("check"), "Copied");
    setTimeout(() => ui.gateDemoCopy.replaceChildren(icon("copy"), "Copy"), 2000);
  } else {
    window.getSelection()?.selectAllChildren(ui.gateDemoCommand);
  }
});

async function signOut() {
  try {
    await api.logout();
  } catch {
    // Already signed out (401) or unreachable: the sign-in card is right either way.
  }
  state.me = null;
  showSignIn();
}

ui.gateSignout.addEventListener("click", signOut);
ui.signOut.addEventListener("click", signOut);

// Refresh and status -------------------------------------------------------------------------

/** Reload the overview and the open tab (and the open drawer when `drawer`). */
async function refreshAll({ silent = false, drawer = false } = {}) {
  if (state.phase !== "shell" || state.refreshing) return;
  state.refreshing = true;
  ui.refresh.disabled = true;
  if (!silent) renderStatus("loading");
  const tasks = [loadOverview(), loadTab(state.tab, { silent: true })];
  if (drawer && !ui.drawer.hidden) tasks.push(reloadDrawer());
  const results = await Promise.all(tasks);
  state.refreshing = false;
  ui.refresh.disabled = false;
  if (state.phase !== "shell") return;
  const failed = results.find((result) => result !== true);
  if (failed) {
    state.lastError = failed;
  } else {
    state.lastError = null;
    state.lastUpdated = Date.now();
  }
  renderStatus();
}

function renderStatus(mode) {
  if (state.phase !== "shell") return;
  let stateName;
  let label;
  if (mode === "loading" && !state.lastUpdated) {
    stateName = "connecting";
    label = "Loading...";
  } else if (state.lastError) {
    stateName = "disconnected";
    label = `Update failed: ${describeError(state.lastError)}`;
  } else if (state.lastUpdated) {
    stateName = state.autoRefresh ? "connected" : "idle";
    label = `Updated ${fmt.formatAgo(new Date(state.lastUpdated).toISOString())}`;
  } else {
    stateName = "connecting";
    label = "Loading...";
  }
  ui.status.dataset.state = stateName;
  ui.statusLabel.textContent = label;
  ui.status.title = state.lastUpdated
    ? `Last updated ${fmt.formatTime(new Date(state.lastUpdated).toISOString())}`
    : "";
}

function scheduleAutoRefresh() {
  clearInterval(state.refreshTimer);
  state.refreshTimer = null;
  ui.autoRefresh.setAttribute("aria-pressed", String(state.autoRefresh));
  ui.autoRefresh.replaceChildren(icon(state.autoRefresh ? "pause" : "play"), "Auto-refresh 15 s");
  ui.autoRefresh.title = state.autoRefresh
    ? "Auto-refresh is on: the overview and the open tab reload every 15 seconds. Click to pause."
    : "Auto-refresh is paused. Click to reload every 15 seconds.";
  if (!state.autoRefresh || state.phase !== "shell") return;
  state.refreshTimer = setInterval(() => {
    if (document.visibilityState === "visible" && !ui.confirmDialog.open) refreshAll({ silent: true });
  }, AUTO_REFRESH_MS);
}

ui.autoRefresh.addEventListener("click", () => {
  state.autoRefresh = !state.autoRefresh;
  scheduleAutoRefresh();
  renderStatus();
  if (state.autoRefresh) refreshAll({ silent: true });
});

ui.refresh.addEventListener("click", () => refreshAll({ drawer: true }));

document.addEventListener("visibilitychange", () => {
  if (
    document.visibilityState === "visible" &&
    state.phase === "shell" &&
    state.autoRefresh &&
    Date.now() - (state.lastUpdated ?? 0) > AUTO_REFRESH_MS
  ) {
    refreshAll({ silent: true });
  }
});

// KPI strip ---------------------------------------------------------------------------------

/** KPI cards are built once and updated in place, so focus survives refreshes. */
const kpi = {};

function kpiCard(key, { label, iconName, onClick, hint }) {
  const value = h("span", { className: "kpi__value" }, "—");
  const sub = h("span", { className: "kpi__sub" }, "");
  const children = [
    h("span", { className: "kpi__label" }, icon(iconName, { size: 15 }), label),
    value,
    sub,
    onClick ? h("span", { className: "kpi__hint" }, hint, icon("chevronRight", { size: 13 })) : null,
  ];
  const node = onClick
    ? h("button", { type: "button", className: "kpi kpi--action", onclick: onClick }, ...children)
    : h("div", { className: "kpi" }, ...children);
  kpi[key] = { node, value, sub };
  return node;
}

function buildKpis() {
  ui.kpis.replaceChildren(
    kpiCard("members", { label: "Members", iconName: "users" }),
    kpiCard("online", { label: "Online collars", iconName: "radio" }),
    kpiCard("stale", { label: "Stale / offline", iconName: "history" }),
    kpiCard("lost", { label: "Lost pets", iconName: "siren", onClick: showLostPets, hint: "Show lost pets" }),
    kpiCard("alerts", { label: "Unacked alerts", iconName: "bell" }),
    kpiCard("failed", {
      label: "Failed deliveries",
      iconName: "send",
      onClick: showDeadLetters,
      hint: "Open dead letters",
    }),
  );
  ui.cellsSummary.replaceChildren(
    kpiCard("cells", { label: "Unique cells", iconName: "radio" }),
    kpiCard("cellObservations", { label: "Observations", iconName: "list" }),
    kpiCard("cellDevices", { label: "Collars seen", iconName: "paw" }),
    kpiCard("cellRsrp", { label: "Avg RSRP", iconName: "gauge" }),
  );
}

function setKpi(key, value, sub, tone = null) {
  const entry = kpi[key];
  entry.value.textContent = value;
  entry.sub.textContent = sub;
  if (tone) entry.node.dataset.tone = tone;
  else delete entry.node.dataset.tone;
}

function renderKpis() {
  const o = state.overview;
  if (!o) return;
  const status = o.devices_by_status ?? {};
  const tiers = o.devices_by_battery_tier ?? {};
  setKpi(
    "members",
    count(o.owners_total),
    `${plural(o.admins_total, "admin")} · ${plural(o.active_sessions_total, "active session")}`,
  );
  const lowBattery = (tiers.low ?? 0) + (tiers.critical ?? 0);
  setKpi(
    "online",
    `${count(status.online)} / ${count(o.devices_total)}`,
    lowBattery > 0
      ? `${count(tiers.low ?? 0)} low · ${count(tiers.critical ?? 0)} critical battery`
      : "collars reporting on schedule",
    "online",
  );
  setKpi(
    "stale",
    `${count(status.stale)} / ${count(status.offline)}`,
    `${count(status.stale)} stale · ${count(status.offline)} offline · ${count(status.never_seen)} never seen`,
    (status.stale ?? 0) + (status.offline ?? 0) > 0 ? "stale" : null,
  );
  setKpi(
    "lost",
    count(o.devices_lost_total),
    o.devices_lost_total > 0 ? "reported lost right now" : "no active lost reports",
    o.devices_lost_total > 0 ? "lost" : null,
  );
  setKpi(
    "alerts",
    count(o.alerts_unacknowledged_total),
    "not yet acknowledged by owners",
    o.alerts_unacknowledged_total > 0 ? "stale" : null,
  );
  setKpi(
    "failed",
    count(o.deliveries_dead_letter_total),
    `dead letter · ${count(o.deliveries_pending_total)} pending`,
    o.deliveries_dead_letter_total > 0 ? "lost" : null,
  );
  ui.kpis.setAttribute("aria-busy", "false");
  ui.tabCounts.members.textContent = count(o.owners_total);
  ui.tabCounts.pets.textContent = count(o.devices_total);
  ui.tabCounts.deliveries.textContent = o.deliveries_dead_letter_total > 0 ? count(o.deliveries_dead_letter_total) : "";
  ui.tabCounts.deliveries.title = o.deliveries_dead_letter_total > 0 ? "Dead-lettered deliveries" : "";
}

async function loadOverview() {
  try {
    state.overview = await api.overview();
    renderKpis();
    return true;
  } catch (error) {
    handleAccessError(error);
    return error;
  }
}

function showLostPets() {
  Object.assign(state.pets, { q: "", status: "", battery: "", lost: true, offset: 0 });
  ui.petsQ.value = "";
  ui.petsStatus.value = "";
  ui.petsBattery.value = "";
  ui.petsLost.checked = true;
  selectTab("pets", { force: true });
}

function showDeadLetters() {
  Object.assign(state.deliveries, { status: "dead_letter", channel: "", offset: 0 });
  ui.deliveriesStatus.value = "dead_letter";
  ui.deliveriesChannel.value = "";
  selectTab("deliveries", { force: true });
}

buildKpis();

// Tabs ---------------------------------------------------------------------------------------

function selectTab(tab, { focus = false, load = true, force = false } = {}) {
  const changed = tab !== state.tab;
  state.tab = tab;
  for (const button of ui.tabs) {
    const selected = button.dataset.tab === tab;
    button.setAttribute("aria-selected", String(selected));
    button.tabIndex = selected ? 0 : -1;
    if (selected && focus) button.focus();
  }
  for (const [name, panel] of Object.entries(ui.panels)) panel.hidden = name !== tab;
  if (location.hash.slice(1) !== tab) history.replaceState(null, "", `#${tab}`);
  if (tab === "map") {
    ensureMap();
    // The map container was hidden: let Leaflet measure it again.
    requestAnimationFrame(() => fleetMap?.invalidateSize());
  }
  if (tab === "cells") {
    ensureCellsMap();
    requestAnimationFrame(() => {
      cellsMap?.invalidateSize();
      fitCellsOnce();
    });
  }
  if (load && (changed || force || !tabData(tab))) loadTab(tab, { silent: !force && Boolean(tabData(tab)) });
}

function tabData(tab) {
  if (tab === "map") return state.fleet.loaded;
  return state[tab]?.data ?? null;
}

function loadTab(tab, options) {
  switch (tab) {
    case "map":
      return loadFleet(options);
    case "members":
      return loadMembers(options);
    case "pets":
      return loadPets(options);
    case "cells":
      return loadCells(options);
    case "deliveries":
      return loadDeliveries(options);
    case "reports":
      return loadReports(options);
    case "audit":
      return loadAudit(options);
    default:
      return Promise.resolve(true);
  }
}

for (const button of ui.tabs) {
  button.addEventListener("click", () => selectTab(button.dataset.tab));
  // Arrow keys, Home and End move between tabs (WAI-ARIA tabs pattern).
  button.addEventListener("keydown", (event) => {
    const index = TABS.indexOf(state.tab);
    const next = {
      ArrowRight: (index + 1) % TABS.length,
      ArrowLeft: (index - 1 + TABS.length) % TABS.length,
      Home: 0,
      End: TABS.length - 1,
    }[event.key];
    if (next === undefined) return;
    event.preventDefault();
    selectTab(TABS[next], { focus: true });
  });
}

// Tables and pagination --------------------------------------------------------------------

/**
 * A data table. `columns`: `{label, className?, render(row)}`; rows with
 * `onRowClick` open on click anywhere in the row (the first cell also holds
 * a real button, for keyboards and screen readers).
 */
function dataTable({ caption, columns, rows, onRowClick, rowClass }) {
  return h(
    "table",
    { className: "admin-table" },
    h("caption", { className: "visually-hidden" }, caption),
    h(
      "thead",
      {},
      h(
        "tr",
        {},
        columns.map((column) => h("th", { scope: "col", className: column.className }, column.label)),
      ),
    ),
    h(
      "tbody",
      {},
      rows.map((row) =>
        h(
          "tr",
          {
            className: [onRowClick ? "is-clickable" : "", rowClass?.(row) ?? ""].join(" ").trim() || null,
            onclick: onRowClick
              ? (event) => {
                  if (event.target.closest("button, a, input, select")) return;
                  onRowClick(row);
                }
              : null,
          },
          columns.map((column) => h("td", { className: column.className }, column.render(row))),
        ),
      ),
    ),
  );
}

function emptyState(title, text) {
  return h(
    "div",
    { className: "admin-empty" },
    h("p", { className: "admin-empty__title" }, title),
    text ? h("p", {}, text) : null,
  );
}

function showLoading(wrap, hasData) {
  wrap.setAttribute("aria-busy", "true");
  if (!hasData)
    wrap.replaceChildren(h("div", { className: "admin-loading" }, h("span", { className: "spinner" }), "Loading..."));
}

function showLoadError(wrap, error, retry) {
  wrap.setAttribute("aria-busy", "false");
  wrap.replaceChildren(
    h(
      "div",
      { className: "admin-error", role: "alert" },
      h("p", {}, h("strong", {}, "Could not load this list. "), describeError(error)),
      h("button", { type: "button", className: "btn btn--sm", onclick: retry }, icon("rotate"), "Try again"),
    ),
  );
}

function renderPager(nav, page, onOffset) {
  if (!page || page.total === 0) {
    nav.replaceChildren();
    return;
  }
  const from = page.offset + 1;
  const to = page.offset + page.items;
  const prev = Math.max(0, page.offset - page.limit);
  const next = page.offset + page.limit;
  nav.replaceChildren(
    h("span", { className: "admin-pager__info" }, `Showing ${count(from)}–${count(to)} of ${count(page.total)}`),
    h(
      "div",
      { className: "admin-pager__buttons" },
      h(
        "button",
        { type: "button", className: "btn btn--sm", disabled: page.offset === 0, onclick: () => onOffset(prev) },
        icon("chevronLeft"),
        "Prev",
      ),
      h(
        "button",
        { type: "button", className: "btn btn--sm", disabled: next >= page.total, onclick: () => onOffset(next) },
        "Next",
        icon("chevronRight"),
      ),
    ),
  );
}

/**
 * Load one page of a listing into `section` (one of state.members, pets, cells,
 * deliveries, reports, audit). Stale answers (a newer request was sent) are dropped;
 * a page past the end (rows deleted meanwhile) steps back to the last page.
 * Resolves true on success, or with the error.
 */
async function loadPage(section, { fetchPage, key, wrap, pager, render }) {
  const request = ++section.request;
  showLoading(wrap, Boolean(section.data));
  try {
    const data = await fetchPage();
    if (request !== section.request) return true;
    const items = data[key] ?? [];
    if (items.length === 0 && section.offset > 0 && data.total > 0) {
      section.offset = Math.max(0, Math.floor((data.total - 1) / PAGE_SIZE) * PAGE_SIZE);
      return loadPage(section, { fetchPage, key, wrap, pager, render });
    }
    section.data = data;
    wrap.setAttribute("aria-busy", "false");
    render(items);
    renderPager(pager, { total: data.total, limit: data.limit, offset: data.offset, items: items.length }, (offset) => {
      section.offset = offset;
      loadTab(state.tab, { silent: true });
      wrap.scrollIntoView({ block: "nearest" });
    });
    return true;
  } catch (error) {
    if (request !== section.request) return true;
    if (handleAccessError(error)) return error;
    showLoadError(wrap, error, () => loadTab(state.tab));
    pager.replaceChildren();
    return error;
  }
}

/** Debounced search box: `apply(value)` runs 300 ms after the last keystroke or on Enter. */
function wireSearch(form, input, apply) {
  let timer = null;
  const run = () => {
    clearTimeout(timer);
    apply(input.value.trim());
  };
  input.addEventListener("input", () => {
    clearTimeout(timer);
    timer = setTimeout(run, SEARCH_DEBOUNCE_MS);
  });
  form.addEventListener("submit", (event) => {
    event.preventDefault();
    run();
  });
}

// Members ------------------------------------------------------------------------------------

function loadMembers() {
  const s = state.members;
  return loadPage(s, {
    fetchPage: () => api.owners({ q: s.q, role: s.role, limit: PAGE_SIZE, offset: s.offset }),
    key: "owners",
    wrap: ui.membersTable,
    pager: ui.membersPager,
    render: renderMembers,
  });
}

function renderMembers(owners) {
  if (owners.length === 0) {
    const filtered = state.members.q || state.members.role;
    ui.membersTable.replaceChildren(
      emptyState(
        filtered ? "No members match these filters" : "No members yet",
        filtered ? "Clear the search or the role filter." : null,
      ),
    );
    return;
  }
  ui.membersTable.replaceChildren(
    dataTable({
      caption: "Members",
      rows: owners,
      onRowClick: (owner) => openOwner(owner.id),
      columns: [
        {
          label: "Member",
          className: "col-main",
          render: (o) =>
            h(
              "div",
              { className: "cell-person" },
              avatar(o.display_name),
              stack(
                linkButton(o.display_name, () => openOwner(o.id), { title: "Open member details" }),
                o.email,
              ),
            ),
        },
        { label: "Handle", render: (o) => o.community_handle ?? h("span", { className: "muted-text" }, "—") },
        { label: "Role", render: (o) => rolePill(o.role) },
        {
          label: "Pets",
          className: "col-num",
          render: (o) =>
            h(
              "span",
              { className: "cell-inline" },
              count(o.device_count),
              o.lost_device_count > 0 ? pill(`${count(o.lost_device_count)} lost`, "lost") : null,
            ),
        },
        { label: "Sessions", className: "col-num", render: (o) => count(o.active_session_count) },
        {
          label: "Unacked alerts",
          className: "col-num",
          render: (o) =>
            o.unacknowledged_alerts_count > 0 ? pill(count(o.unacknowledged_alerts_count), "stale") : "0",
        },
        { label: "Last fix", className: "col-time", render: (o) => timeCell(o.last_seen_at, { never: "Never" }) },
        {
          label: "Registered",
          className: "col-time",
          render: (o) =>
            h("time", { dateTime: o.created_at, title: fmt.formatTime(o.created_at) }, formatDate(o.created_at)),
        },
      ],
    }),
  );
}

wireSearch(ui.membersForm, ui.membersQ, (q) => {
  if (q === state.members.q) return;
  state.members.q = q;
  state.members.offset = 0;
  loadMembers();
});

ui.membersRole.addEventListener("change", () => {
  state.members.role = ui.membersRole.value;
  state.members.offset = 0;
  loadMembers();
});

// Pets & collars ------------------------------------------------------------------------------

function loadPets() {
  const s = state.pets;
  return loadPage(s, {
    fetchPage: () =>
      api.devices({
        q: s.q,
        status: s.status,
        battery_tier: s.battery,
        lost_only: s.lost ? "true" : "",
        limit: PAGE_SIZE,
        offset: s.offset,
      }),
    key: "devices",
    wrap: ui.petsTable,
    pager: ui.petsPager,
    render: renderPets,
  });
}

function countBadges(device) {
  return h(
    "span",
    { className: "cell-inline cell-badges" },
    pill(plural(device.active_safe_zones_count, "zone"), "muted", { title: "Active safe zones" }),
    pill(
      plural(device.unacknowledged_alerts_count, "alert"),
      device.unacknowledged_alerts_count > 0 ? "stale" : "muted",
      {
        title: "Unacknowledged alerts",
      },
    ),
    pill(
      `${count(device.dead_letter_deliveries_count)} failed`,
      device.dead_letter_deliveries_count > 0 ? "lost" : "muted",
      {
        title: "Dead-lettered deliveries",
      },
    ),
  );
}

function renderPets(devices) {
  if (devices.length === 0) {
    const s = state.pets;
    const filtered = s.q || s.status || s.battery || s.lost;
    ui.petsTable.replaceChildren(
      emptyState(
        filtered ? "No pets match these filters" : "No collars registered yet",
        filtered ? "Clear the search or the filters." : "Owners register collars from the live map.",
      ),
    );
    return;
  }
  ui.petsTable.replaceChildren(
    dataTable({
      caption: "Pets and collars",
      rows: devices,
      onRowClick: (device) => openDevice(device.id),
      rowClass: (device) => (device.is_lost ? "is-lost" : ""),
      columns: [
        {
          label: "Pet",
          className: "col-main",
          render: (d) =>
            stack(
              linkButton(d.name, () => openDevice(d.id), { title: "Open the device inspector" }),
              d.hardware_id,
              { mono: true },
            ),
        },
        { label: "Owner", render: (d) => ownerLabel(d.owner) },
        {
          label: "Status",
          render: (d) =>
            h("span", { className: "cell-inline" }, d.is_lost ? lostPill() : null, statusPill(d.operational_status)),
        },
        { label: "Battery", render: (d) => tierPill(d.battery_tier) },
        {
          label: "Mode",
          render: (d) =>
            pill(MODE_LABEL[d.tracking_mode] ?? d.tracking_mode, d.tracking_mode === "live" ? "live" : "muted"),
        },
        { label: "Visibility", render: visibilityLabel },
        { label: "Zones · alerts · failed", render: countBadges },
        {
          label: "Last fix",
          className: "col-time",
          render: (d) => timeCell(d.last_location?.recorded_at, { never: "Never" }),
        },
      ],
    }),
  );
}

wireSearch(ui.petsForm, ui.petsQ, (q) => {
  if (q === state.pets.q) return;
  state.pets.q = q;
  state.pets.offset = 0;
  loadPets();
});

for (const [control, key, read] of [
  [ui.petsStatus, "status", () => ui.petsStatus.value],
  [ui.petsBattery, "battery", () => ui.petsBattery.value],
  [ui.petsLost, "lost", () => ui.petsLost.checked],
]) {
  control.addEventListener("change", () => {
    state.pets[key] = read();
    state.pets.offset = 0;
    loadPets();
  });
}

// Deliveries ---------------------------------------------------------------------------------

function loadDeliveries() {
  const s = state.deliveries;
  return loadPage(s, {
    fetchPage: () => api.deliveries({ status: s.status, channel: s.channel, limit: PAGE_SIZE, offset: s.offset }),
    key: "deliveries",
    wrap: ui.deliveriesTable,
    pager: ui.deliveriesPager,
    render: renderDeliveries,
  });
}

function deliveryWhen(d) {
  if (d.status === "dead_letter") return stack(timeCell(d.dead_lettered_at), "dead-lettered");
  if (d.status === "delivered") return stack(timeCell(d.delivered_at), "delivered");
  return stack(
    d.next_attempt_at ? h("time", { dateTime: d.next_attempt_at }, fmt.formatTime(d.next_attempt_at).slice(11)) : "—",
    "next attempt",
  );
}

function deliveryResult(d) {
  const code = Number.isFinite(d.last_status_code) ? `HTTP ${d.last_status_code}` : null;
  if (!code && !d.last_error) return h("span", { className: "muted-text" }, "—");
  return h(
    "div",
    { className: "cell-stack" },
    code ? h("span", { className: "cell-stack__main mono" }, code) : null,
    d.last_error ? h("span", { className: "cell-stack__sub cell-error", title: d.last_error }, d.last_error) : null,
  );
}

/** One-click retry of a dead-lettered delivery; `after` reloads what shows it. */
async function retryDelivery(delivery, button, after) {
  if (button) {
    button.disabled = true;
    button.replaceChildren(icon("rotate"), "Retrying...");
  }
  try {
    await api.retryDelivery(delivery.id);
    showToast(
      `Delivery requeued: the ${CHANNEL_LABEL[delivery.channel] ?? delivery.channel} to ${delivery.owner_email ?? "the owner"} is sent again now.`,
      { tone: "success" },
    );
  } catch (error) {
    if (handleAccessError(error)) return;
    showToast(`Could not retry the delivery: ${describeError(error)}`, { tone: error.conflict ? "warning" : "danger" });
  }
  await after();
  if (button?.isConnected) {
    button.disabled = false;
    button.replaceChildren(icon("rotate"), "Retry");
  }
}

function retryButton(delivery, after) {
  const button = h(
    "button",
    {
      type: "button",
      className: "btn btn--soft btn--sm",
      title: "Requeue this delivery with a fresh set of attempts",
      onclick: (event) => {
        event.stopPropagation();
        retryDelivery(delivery, button, after);
      },
    },
    icon("rotate"),
    "Retry",
  );
  return button;
}

function renderDeliveries(deliveries) {
  if (deliveries.length === 0) {
    const s = state.deliveries;
    const title =
      s.status === "dead_letter" && !s.channel
        ? "No dead-lettered deliveries"
        : s.status || s.channel
          ? "No deliveries match these filters"
          : "No deliveries yet";
    const text = s.status === "dead_letter" ? "Every alert delivery succeeded or is still being retried." : null;
    ui.deliveriesTable.replaceChildren(emptyState(title, text));
    return;
  }
  ui.deliveriesTable.replaceChildren(
    dataTable({
      caption: "Alert deliveries",
      rows: deliveries,
      rowClass: (d) => (d.status === "dead_letter" ? "is-failed" : ""),
      columns: [
        { label: "Status", render: (d) => deliveryPill(d.status) },
        { label: "Channel", render: (d) => CHANNEL_LABEL[d.channel] ?? d.channel },
        {
          label: "Owner",
          render: (d) =>
            stack(
              linkButton(d.owner_display_name ?? d.owner_email, () => openOwner(d.owner_id)),
              d.owner_email,
            ),
        },
        {
          label: "Pet & alert",
          className: "col-wide",
          render: (d) =>
            stack(
              d.device_id ? linkButton(d.device_name ?? "Pet", () => openDevice(d.device_id)) : (d.device_name ?? "—"),
              `${ALERT_LABEL[d.alert_type] ?? d.alert_type}${d.alert_message ? ` · ${d.alert_message}` : ""}`,
            ),
        },
        { label: "Attempts", className: "col-num", render: (d) => `${count(d.attempts)}/${count(d.max_attempts)}` },
        { label: "Last result", className: "col-wide", render: deliveryResult },
        { label: "When", className: "col-time", render: deliveryWhen },
        { label: "Created", className: "col-time", render: (d) => timeCell(d.created_at) },
        {
          label: h("span", { className: "visually-hidden" }, "Actions"),
          className: "col-actions",
          render: (d) =>
            d.status === "dead_letter" ? retryButton(d, () => Promise.all([loadDeliveries(), loadOverview()])) : null,
        },
      ],
    }),
  );
}

for (const [control, key] of [
  [ui.deliveriesStatus, "status"],
  [ui.deliveriesChannel, "channel"],
]) {
  control.addEventListener("change", () => {
    state.deliveries[key] = control.value;
    state.deliveries.offset = 0;
    loadDeliveries();
  });
}

// Community reports ----------------------------------------------------------------------------

function loadReports() {
  const s = state.reports;
  return loadPage(s, {
    fetchPage: () =>
      api.communityReports({ status: s.status, flagged_only: s.flagged, limit: PAGE_SIZE, offset: s.offset }),
    key: "reports",
    wrap: ui.reportsTable,
    pager: ui.reportsPager,
    render: renderReports,
  });
}

const reportName = (report) => report.pet_name || `${REPORT_KIND_LABEL[report.kind] ?? "Report"}, ${report.colors}`;

/** The report's photos, to judge it by; a removed report has none to show. */
function reportPhotos(report) {
  if (report.status === "removed" || !UUID.test(report.id)) return null;
  const photos = (report.photos ?? []).filter((photo) => UUID.test(photo?.id));
  if (photos.length === 0) return null;
  return h(
    "div",
    { className: "report-photos" },
    photos.map((photo, index) => {
      const url = `/api/v1/community/reports/${report.id}/photos/${photo.id}`;
      return h(
        "a",
        { href: url, target: "_blank", rel: "noopener" },
        h("img", { src: url, alt: `${reportName(report)}, photo ${index + 1}`, loading: "lazy" }),
      );
    }),
  );
}

async function removeReport(report, button) {
  const confirmed = await confirmAction({
    title: "Remove this report?",
    message: `"${reportName(report)}" disappears from the public map, with its photos and comments. This cannot be undone.`,
    confirmLabel: "Remove report",
  });
  if (!confirmed) return;
  button.disabled = true;
  try {
    const { changed } = await api.removeCommunityReport(report.id);
    showToast(changed ? "Report removed." : "That report had already been removed.", { tone: "success" });
  } catch (error) {
    if (handleAccessError(error)) return;
    showToast(`Could not remove the report: ${describeError(error)}`, { tone: "danger" });
  }
  await loadReports();
  if (button.isConnected) button.disabled = false;
}

function renderReports(reports) {
  if (reports.length === 0) {
    const s = state.reports;
    ui.reportsTable.replaceChildren(
      s.flagged
        ? emptyState("No flagged reports", "Reports that visitors flag as spam or abuse appear here.")
        : emptyState(s.status ? "No reports with this status" : "No community reports yet", null),
    );
    return;
  }
  ui.reportsTable.replaceChildren(
    dataTable({
      caption: "Community reports",
      rows: reports,
      rowClass: (r) => (r.flag_count > 0 && r.status === "active" ? "is-failed" : ""),
      columns: [
        {
          label: "Flags",
          className: "col-num",
          render: (r) => (r.flag_count > 0 ? pill(count(r.flag_count), "lost") : "0"),
        },
        {
          label: "Report",
          className: "col-wide",
          render: (r) =>
            h(
              "div",
              { className: "cell-stack" },
              h("span", { className: "cell-stack__main" }, reportName(r)),
              h("span", { className: "report-text" }, r.description),
              reportPhotos(r),
            ),
        },
        {
          label: "Kind",
          render: (r) => pill(REPORT_KIND_LABEL[r.kind] ?? r.kind, r.kind === "found" ? "online" : "critical"),
        },
        { label: "Status", render: (r) => pill(REPORT_STATUS_LABEL[r.status] ?? r.status) },
        { label: "Contact", render: (r) => stack(r.contact_name ?? "—", r.contact_info) },
        {
          label: "Posted by",
          render: (r) =>
            r.owner_id ? linkButton(r.owner_email ?? shortId(r.owner_id), () => openOwner(r.owner_id)) : "No account",
        },
        { label: "Posted", className: "col-time", render: (r) => timeCell(r.created_at) },
        {
          label: h("span", { className: "visually-hidden" }, "Actions"),
          className: "col-actions",
          render: (r) =>
            r.status === "removed"
              ? null
              : h(
                  "div",
                  { className: "report-actions" },
                  h("a", { className: "btn btn--sm", href: `/app?report=${encodeURIComponent(r.id)}` }, "View"),
                  h(
                    "button",
                    {
                      type: "button",
                      className: "btn btn--danger-ghost btn--sm",
                      onclick: (event) => removeReport(r, event.currentTarget),
                    },
                    "Remove report",
                  ),
                ),
        },
      ],
    }),
  );
}

for (const [control, key, read] of [
  [ui.reportsStatus, "status", () => ui.reportsStatus.value],
  [ui.reportsFlagged, "flagged", () => ui.reportsFlagged.checked],
]) {
  control.addEventListener("change", () => {
    state.reports[key] = read();
    state.reports.offset = 0;
    loadReports();
  });
}

// Audit log ------------------------------------------------------------------------------------

function loadAudit() {
  const s = state.audit;
  return loadPage(s, {
    fetchPage: () => api.auditLogs({ action: s.action, limit: PAGE_SIZE, offset: s.offset }),
    key: "audit_logs",
    wrap: ui.auditTable,
    pager: ui.auditPager,
    render: renderAudit,
  });
}

/** A one-line, human-readable summary of an audit entry's metadata. */
function auditSummary(entry) {
  const m = entry.metadata ?? {};
  switch (entry.action) {
    case "owner_role_changed":
      return `${m.target_email ?? "Owner"}: ${m.previous_role ?? "?"} → ${m.new_role ?? "?"}`;
    case "owner_sessions_revoked":
      return `Signed ${m.target_email ?? "the owner"} out everywhere: ${plural(Number(m.revoked_sessions) || 0, "session")} revoked`;
    case "device_lost_cleared": {
      const parts = [`Cleared the lost report of ${m.device_name ?? "a pet"}`];
      if (m.was_effectively_lost === false) parts.push("(the report had already expired)");
      if (m.tracking_mode_reverted) parts.push("· tracking mode back to normal");
      return parts.join(" ");
    }
    case "delivery_retried":
      return `Requeued a ${CHANNEL_LABEL[m.channel] ?? m.channel ?? ""} delivery after ${plural(Number(m.previous_attempts) || 0, "attempt")}`;
    case "community_report_removed":
      return `Removed ${m.kind === "found" ? "a found dog" : "a lost dog"} report${m.pet_name ? ` (${m.pet_name})` : ""} with ${plural(Number(m.flag_count) || 0, "flag")}`;
    default:
      return Object.entries(m)
        .map(([key, value]) => `${key}: ${typeof value === "object" ? JSON.stringify(value) : String(value)}`)
        .join(" · ");
  }
}

function auditTarget(entry) {
  const label = `${String(entry.target_type).replaceAll("_", " ")} ${shortId(entry.target_id)}`;
  if (entry.target_type === "owner")
    return linkButton(label, () => openOwner(entry.target_id), { title: entry.target_id });
  if (entry.target_type === "device")
    return linkButton(label, () => openDevice(entry.target_id), { title: entry.target_id });
  return h("span", { className: "mono", title: entry.target_id }, label);
}

function renderAudit(entries) {
  if (entries.length === 0) {
    ui.auditTable.replaceChildren(
      emptyState(
        state.audit.action ? "No entries for this action" : "No support actions yet",
        "Role changes, session revocations, cleared lost reports, delivery retries and removed community reports appear here.",
      ),
    );
    return;
  }
  ui.auditTable.replaceChildren(
    dataTable({
      caption: "Audit log",
      rows: entries,
      columns: [
        {
          label: "When",
          className: "col-time",
          render: (e) =>
            stack(h("time", { dateTime: e.created_at }, fmt.formatTime(e.created_at)), fmt.formatAgo(e.created_at)),
        },
        { label: "Actor", render: (e) => e.actor_email },
        { label: "Action", render: (e) => pill(ACTION_LABEL[e.action] ?? e.action, ACTION_TONE[e.action] ?? "muted") },
        { label: "Target", render: auditTarget },
        { label: "Details", className: "col-wide", render: (e) => auditSummary(e) },
      ],
    }),
  );
}

ui.auditAction.addEventListener("change", () => {
  state.audit.action = ui.auditAction.value;
  state.audit.offset = 0;
  loadAudit();
});

// Fleet map ------------------------------------------------------------------------------------

let fleetMap = null;
let fleetLayer = null;
let focusRing = null;
const fleetMarkers = new Map();

const MAP_FILTERS = [
  { key: "all", label: "All", test: () => true },
  { key: "lost", label: "Lost only", test: (d) => d.is_lost },
  { key: "online", label: "Online", test: (d) => d.operational_status === "online" },
  { key: "stale", label: "Stale", test: (d) => d.operational_status === "stale" },
  { key: "offline", label: "Offline", test: (d) => d.operational_status === "offline" },
  {
    key: "battery",
    label: "Low/critical battery",
    test: (d) => d.battery_tier === "low" || d.battery_tier === "critical",
  },
];

/** A Leaflet map with the OSM tiles and `panes` (`[name, zIndex]`), or null without Leaflet. */
function createMap(container, panes) {
  if (typeof L === "undefined") {
    container.replaceChildren(
      emptyState("The map could not load", "Leaflet is loaded from unpkg.com: check the network or content blockers."),
    );
    return null;
  }
  const map = L.map(container, { worldCopyJump: true }).setView([20, 0], 2);
  L.tileLayer(OSM_TILES, { maxZoom: 19, attribution: OSM_ATTRIBUTION }).addTo(map);
  for (const [name, zIndex] of panes) map.createPane(name).style.zIndex = String(zIndex);
  return map;
}

function ensureMap() {
  if (fleetMap) return fleetMap;
  fleetMap = createMap(ui.fleetMap, [
    ["fleet-halos", 440],
    ["fleet-pins", 450],
    ["fleet-lost", 455],
  ]);
  if (fleetMap) fleetLayer = L.layerGroup().addTo(fleetMap);
  return fleetMap;
}

/** Pulse a ring around `latlng` for a few seconds, to find it on a busy map. */
function pulseRing(map, pane, latlng, color) {
  focusRing?.remove();
  const ring = L.circleMarker(latlng, {
    pane,
    radius: 26,
    className: "alert-pulse",
    color,
    weight: 3,
    fill: false,
    interactive: false,
  }).addTo(map);
  focusRing = ring;
  setTimeout(() => {
    ring.remove();
    if (focusRing === ring) focusRing = null;
  }, 3500);
}

const markerKind = (device) => (device.is_lost ? "lost" : device.operational_status);

async function loadFleet({ silent = false } = {}) {
  const fleet = state.fleet;
  const request = ++fleet.request;
  if (!silent || !fleet.loaded) ui.mapNote.textContent = "Loading collars...";
  try {
    const devices = [];
    let total = 0;
    let offset = 0;
    do {
      const page = await api.devices({ limit: MAP_PAGE_SIZE, offset });
      if (request !== fleet.request) return true;
      total = page.total;
      devices.push(...page.devices);
      offset += page.devices.length;
      if (page.devices.length === 0) break;
    } while (offset < total && offset < MAP_MAX_DEVICES);
    fleet.devices = devices;
    fleet.total = total;
    fleet.loaded = true;
    renderFleet();
    return true;
  } catch (error) {
    if (request !== fleet.request) return true;
    if (handleAccessError(error)) return error;
    ui.mapNote.textContent = `Could not load the fleet: ${describeError(error)}`;
    return error;
  }
}

function fleetTooltip(device) {
  return h(
    "div",
    { className: "fleet-tooltip" },
    h("strong", {}, device.name),
    h("span", {}, device.owner ? `${device.owner.display_name} · ${device.owner.email}` : "No owner (legacy collar)"),
    h(
      "span",
      { className: "fleet-tooltip__meta" },
      device.is_lost ? "LOST · " : "",
      `${STATUS_LABEL[device.operational_status] ?? device.operational_status} · battery ${TIER_LABEL[device.battery_tier] ?? device.battery_tier}`,
    ),
    device.last_location
      ? h("span", { className: "fleet-tooltip__meta" }, `Last fix ${fmt.formatAgo(device.last_location.recorded_at)}`)
      : null,
  );
}

function renderFleetFilters(located) {
  ui.mapFilters.replaceChildren(
    ...MAP_FILTERS.map((filter) => {
      const n = located.filter(filter.test).length;
      const selected = state.fleet.filter === filter.key;
      return h(
        "button",
        {
          type: "button",
          className: `admin-chip admin-chip--${filter.key}`,
          "aria-pressed": String(selected),
          onclick: () => {
            state.fleet.filter = filter.key;
            renderFleet();
          },
        },
        filter.label,
        h("span", { className: "admin-chip__count" }, count(n)),
      );
    }),
  );
}

function renderFleet() {
  const fleet = state.fleet;
  const located = fleet.devices.filter((device) => device.last_location);
  renderFleetFilters(located);
  const filter = MAP_FILTERS.find((f) => f.key === fleet.filter) ?? MAP_FILTERS[0];
  const shown = located.filter(filter.test);

  const noFix = fleet.devices.length - located.length;
  const notes = [`${count(shown.length)} of ${plural(located.length, "collar")} with a position`];
  if (noFix > 0) notes.push(`${count(noFix)} never reported`);
  if (fleet.total > fleet.devices.length)
    notes.push(`first ${count(fleet.devices.length)} of ${count(fleet.total)} loaded`);
  ui.mapNote.textContent = notes.join(" · ");

  if (!ensureMap()) return;
  fleetLayer.clearLayers();
  fleetMarkers.clear();
  for (const device of shown) {
    const kind = markerKind(device);
    const latlng = [device.last_location.latitude, device.last_location.longitude];
    if (kind === "lost") {
      L.circleMarker(latlng, {
        pane: "fleet-halos",
        radius: 22,
        className: "lost-halo",
        color: COLORS.lost,
        weight: 2,
        fillColor: COLORS.lost,
        fillOpacity: 0.2,
        interactive: false,
      }).addTo(fleetLayer);
    }
    const marker = L.circleMarker(latlng, {
      pane: kind === "lost" ? "fleet-lost" : "fleet-pins",
      radius: kind === "lost" ? 10 : 8,
      color: "#ffffff",
      weight: 3,
      fillColor: COLORS[kind] ?? COLORS.offline,
      fillOpacity: 1,
    });
    marker.bindTooltip(() => fleetTooltip(device), { direction: "top", offset: [0, -8] });
    marker.on("click", () => openDevice(device.id));
    marker.addTo(fleetLayer);
    fleetMarkers.set(device.id, marker);
  }
  if (!fleet.fitted && located.length > 0) {
    fleet.fitted = true;
    fitFleet({ animate: false });
  }
}

function fitFleet({ animate = true } = {}) {
  if (!ensureMap()) return;
  const points = [...fleetMarkers.values()].map((marker) => marker.getLatLng());
  if (points.length === 0) {
    if (state.fleet.loaded) showToast("No collar with a position matches this filter.", { tone: "warning" });
    return;
  }
  if (points.length === 1) fleetMap.setView(points[0], FOCUS_ZOOM, { animate });
  else fleetMap.fitBounds(L.latLngBounds(points), { padding: [48, 48], maxZoom: FOCUS_ZOOM, animate });
}

ui.mapFit.addEventListener("click", () => fitFleet());

/** Close the drawer, switch to the map and center it on `device`'s last fix. */
async function showOnMap(device) {
  const location = device.last_location;
  if (!location) return;
  closeDrawer({ restoreFocus: false });
  const filter = MAP_FILTERS.find((f) => f.key === state.fleet.filter);
  if (filter && !filter.test(device)) {
    state.fleet.filter = "all";
    if (state.fleet.loaded) renderFleet();
  }
  state.fleet.fitted = true;
  selectTab("map");
  if (!ensureMap()) return;
  const latlng = [location.latitude, location.longitude];
  requestAnimationFrame(() => {
    fleetMap.invalidateSize();
    fleetMap.setView(latlng, Math.max(fleetMap.getZoom(), FOCUS_ZOOM), { animate: true });
    pulseRing(fleetMap, "fleet-halos", latlng, COLORS[markerKind(device)] ?? COLORS.offline);
    fleetMarkers.get(device.id)?.openTooltip();
  });
}

// Cell towers -----------------------------------------------------------------------------------

let cellsMap = null;
let cellsLayer = null;
const cellMarkers = new Map();

const cellKey = (cell) => [cell.rat, cell.mcc, cell.mnc, cell.tac, cell.cell_id].join("/");
const ratLabel = (rat) => RAT_LABEL[rat] ?? String(rat);
const isLocated = (cell) => fmt.isFiniteNumber(cell.centroid_lat) && fmt.isFiniteNumber(cell.centroid_lng);
const coverageRadius = (cell) => Math.max(cell.spread_radius_m ?? 0, CELL_MIN_RADIUS_M);
/** A radio value as text; averages keep the one decimal the API sends. */
const signalValue = (value) => (fmt.isFiniteNumber(value) ? String(value) : "—");

/** `strong` from -95 dBm, `fair` down to -110 dBm, `weak` below, `none` without RSRP. */
function signalLevel(rsrp) {
  if (!fmt.isFiniteNumber(rsrp)) return "none";
  if (rsrp >= -95) return "strong";
  return rsrp >= -110 ? "fair" : "weak";
}

/** An RSRP colored by its level; `named` says what it is where no column header does. */
function rsrpPill(rsrp, { named = false } = {}) {
  const { label, tone } = SIGNAL[signalLevel(rsrp)];
  const text = fmt.isFiniteNumber(rsrp) ? `${named ? "RSRP " : ""}${rsrp} dBm` : "No RSRP";
  return pill(text, tone, { title: label });
}

/** The first `max` of a list of numbers, and how many more there are. */
function numberList(values, max = 3) {
  if (!Array.isArray(values) || values.length === 0) return "—";
  const more = values.length - max;
  return values.slice(0, max).join(", ") + (more > 0 ? ` +${more}` : "");
}

/** The table page first, then the map, which shows every matching cell and not only that page. */
async function loadCells() {
  const s = state.cells;
  let rendered = false;
  const result = await loadPage(s, {
    fetchPage: () => api.cells({ q: s.q, rat: s.rat, limit: PAGE_SIZE, offset: s.offset }),
    key: "cells",
    wrap: ui.cellsTable,
    pager: ui.cellsPager,
    render: (cells) => {
      rendered = true;
      renderCells(cells);
    },
  });
  // Not rendered: it failed, or a newer request (which loads its own map) replaced it.
  return rendered ? loadCellsMap() : result;
}

async function loadCellsMap() {
  const s = state.cells;
  const request = ++s.mapRequest;
  if (!s.located) ui.cellsNote.textContent = "Loading coverage...";
  try {
    let cells = s.data?.cells ?? [];
    let total = s.data?.total ?? 0;
    // A single page holds every match: no need to ask for them again.
    if (cells.length < total) {
      cells = [];
      do {
        const page = await api.cells({ q: s.q, rat: s.rat, limit: MAP_PAGE_SIZE, offset: cells.length });
        if (request !== s.mapRequest) return true;
        total = page.total;
        cells.push(...page.cells);
        if (page.cells.length === 0) break;
      } while (cells.length < total && cells.length < MAP_MAX_CELLS);
    }
    s.located = cells.filter(isLocated);
    renderCellsMap({ loaded: cells.length, total });
    return true;
  } catch (error) {
    if (request !== s.mapRequest) return true;
    if (handleAccessError(error)) return error;
    ui.cellsNote.textContent = `Could not load the coverage map: ${describeError(error)}`;
    return error;
  }
}

function renderCellsSummary() {
  const s = state.cells;
  const summary = s.data?.summary;
  if (!summary) return;
  const level = signalLevel(summary.avg_rsrp);
  setKpi("cells", count(summary.unique_cells), `${count(summary.geolocated_cells)} with GNSS coverage`);
  setKpi("cellObservations", count(summary.total_observations), "uploads that reported their cell");
  setKpi("cellDevices", count(summary.unique_devices), "reported at least one of these cells");
  setKpi(
    "cellRsrp",
    fmt.isFiniteNumber(summary.avg_rsrp) ? `${summary.avg_rsrp} dBm` : "—",
    SIGNAL[level].label,
    level === "none" ? null : SIGNAL[level].tone,
  );
  ui.cellsSummary.setAttribute("aria-busy", "false");
  // The tab counts are platform totals: leave the last one while a filter is on.
  if (!s.q && !s.rat) ui.tabCounts.cells.textContent = count(summary.unique_cells);
}

function renderCells(cells) {
  renderCellsSummary();
  if (cells.length === 0) {
    const filtered = state.cells.q || state.cells.rat;
    ui.cellsTable.replaceChildren(
      emptyState(
        filtered ? "No cells match these filters" : "No cells reported yet",
        filtered ? "Clear the search or the radio filter." : "Collars report their serving cell with their uploads.",
      ),
    );
    return;
  }
  ui.cellsTable.replaceChildren(
    dataTable({
      caption: "Cell towers",
      rows: cells,
      onRowClick: (cell) => openCell(cell),
      columns: [
        {
          label: "Cell",
          className: "col-main",
          render: (c) =>
            stack(
              linkButton(`${c.mcc}-${c.mnc} · ${c.tac} · ${c.cell_id}`, () => openCell(c), {
                title: "MCC-MNC · TAC · cell ID: open the cell details",
              }),
              c.enodeb_id === null ? null : `eNodeB ${c.enodeb_id} / sector ${c.sector_id}`,
              { mono: true },
            ),
        },
        {
          label: "Radio",
          render: (c) =>
            stack(
              pill(ratLabel(c.rat), "info"),
              [
                c.band,
                c.earfcns.length > 0 ? `EARFCN ${numberList(c.earfcns)}` : null,
                c.pcis.length > 0 ? `PCI ${numberList(c.pcis)}` : null,
              ]
                .filter(Boolean)
                .join(" · "),
            ),
        },
        {
          label: "Avg signal",
          render: (c) =>
            stack(
              rsrpPill(c.rsrp.avg, { named: true }),
              `RSRQ ${signalValue(c.rsrq.avg)} · RSSI ${signalValue(c.rssi.avg)} · SINR ${signalValue(c.sinr.avg)}`,
            ),
        },
        {
          label: "Coverage",
          className: "col-num",
          render: (c) =>
            isLocated(c)
              ? `~${fmt.formatDistance(c.spread_radius_m)} · ${plural(c.gnss_samples, "fix", "fixes")}`
              : h("span", { className: "muted-text" }, "No GNSS"),
        },
        {
          label: "Activity",
          className: "col-num",
          render: (c) => `${count(c.observations_count)} obs · ${plural(c.devices_count, "collar")}`,
        },
        { label: "Last seen", className: "col-time", render: (c) => timeCell(c.last_seen_at) },
      ],
    }),
  );
}

function ensureCellsMap() {
  if (cellsMap) return cellsMap;
  cellsMap = createMap(ui.cellsMap, [
    ["cell-coverage", 440],
    ["cell-centroids", 450],
  ]);
  if (cellsMap) cellsLayer = L.layerGroup().addTo(cellsMap);
  return cellsMap;
}

function cellTooltip(cell) {
  return h(
    "div",
    { className: "fleet-tooltip" },
    h("strong", {}, `Cell ${cell.cell_id}`),
    h("span", {}, [ratLabel(cell.rat), cell.band].filter(Boolean).join(" · ")),
    h(
      "span",
      { className: "fleet-tooltip__meta" },
      `${fmt.isFiniteNumber(cell.rsrp.avg) ? `RSRP ${cell.rsrp.avg} dBm` : "No RSRP"} · ${count(cell.observations_count)} obs.`,
    ),
  );
}

function renderCellsMap({ loaded, total }) {
  const located = state.cells.located ?? [];
  const notes = [`${count(located.length)} of ${plural(loaded, "cell")} with GNSS coverage`];
  if (total > loaded) notes.push(`first ${count(loaded)} of ${count(total)} loaded`);
  ui.cellsNote.textContent = notes.join(" · ");

  if (!ensureCellsMap()) return;
  cellsLayer.clearLayers();
  cellMarkers.clear();
  // The API lists the most recent first: draw it last, on top of cells heard from the same place.
  for (const cell of [...located].reverse()) {
    const latlng = [cell.centroid_lat, cell.centroid_lng];
    const { color } = SIGNAL[signalLevel(cell.rsrp.avg)];
    L.circle(latlng, {
      pane: "cell-coverage",
      radius: coverageRadius(cell),
      color,
      weight: 1.5,
      fillColor: color,
      fillOpacity: 0.14,
      interactive: false,
    }).addTo(cellsLayer);
    const marker = L.circleMarker(latlng, {
      pane: "cell-centroids",
      radius: 8,
      color: "#ffffff",
      weight: 3,
      fillColor: color,
      fillOpacity: 1,
    });
    marker.bindTooltip(() => cellTooltip(cell), { direction: "top", offset: [0, -8] });
    marker.on("click", () => openCell(cell));
    marker.addTo(cellsLayer);
    cellMarkers.set(cellKey(cell), marker);
  }
  fitCellsOnce();
}

const coverageBounds = (cell) => L.latLng(cell.centroid_lat, cell.centroid_lng).toBounds(2 * coverageRadius(cell));

function fitCells({ animate = true } = {}) {
  if (!ensureCellsMap()) return;
  const located = state.cells.located ?? [];
  if (located.length === 0) {
    if (state.cells.located) showToast("No matching cell has GNSS coverage.", { tone: "warning" });
    return;
  }
  const bounds = L.latLngBounds([]);
  for (const cell of located) bounds.extend(coverageBounds(cell));
  cellsMap.fitBounds(bounds, { padding: [32, 32], maxZoom: CELL_MAX_ZOOM, animate });
}

/** The first fit waits for both the cells and a visible map: a hidden one has no size to fit. */
function fitCellsOnce() {
  if (state.cells.fitted || state.tab !== "cells" || !cellsMap || !state.cells.located?.length) return;
  state.cells.fitted = true;
  fitCells({ animate: false });
}

ui.cellsFit.addEventListener("click", () => fitCells());

wireSearch(ui.cellsForm, ui.cellsQ, (q) => {
  if (q === state.cells.q) return;
  state.cells.q = q;
  state.cells.offset = 0;
  loadCells();
});

ui.cellsRat.addEventListener("change", () => {
  state.cells.rat = ui.cellsRat.value;
  state.cells.offset = 0;
  loadCells();
});

/** Close the drawer and frame `cell`'s coverage on the Cell towers map. */
function showCellOnMap(cell) {
  if (!isLocated(cell)) return;
  closeDrawer({ restoreFocus: false });
  state.cells.fitted = true;
  selectTab("cells");
  if (!ensureCellsMap()) return;
  requestAnimationFrame(() => {
    ui.cellsMap.scrollIntoView({ block: "center" });
    cellsMap.invalidateSize();
    cellsMap.fitBounds(coverageBounds(cell), { padding: [32, 32], maxZoom: CELL_MAX_ZOOM, animate: true });
    const color = SIGNAL[signalLevel(cell.rsrp.avg)].color;
    pulseRing(cellsMap, "cell-coverage", [cell.centroid_lat, cell.centroid_lng], color);
    cellMarkers.get(cellKey(cell))?.openTooltip();
  });
}

// Drawer ------------------------------------------------------------------------------------------

function openDrawerShell() {
  if (!ui.drawer.hidden) return;
  state.drawer.opener = document.activeElement instanceof HTMLElement ? document.activeElement : null;
  ui.drawer.hidden = false;
  ui.drawerBackdrop.hidden = false;
  ui.shell.inert = true;
  ui.skipLink.inert = true;
  document.body.classList.add("has-drawer");
  ui.drawer.focus({ preventScroll: true });
}

function closeDrawer({ restoreFocus = true } = {}) {
  if (ui.drawer.hidden) return;
  ui.drawer.hidden = true;
  ui.drawerBackdrop.hidden = true;
  ui.shell.inert = false;
  ui.skipLink.inert = false;
  document.body.classList.remove("has-drawer");
  state.drawer.stack = [];
  state.drawer.request++;
  ui.drawerBody.replaceChildren();
  const opener = state.drawer.opener;
  state.drawer.opener = null;
  if (restoreFocus && opener?.isConnected) opener.focus({ preventScroll: true });
}

function setDrawerHeader({ kicker, title, sub }) {
  ui.drawerKicker.textContent = kicker;
  ui.drawerTitle.textContent = title;
  ui.drawerSub.textContent = sub ?? "";
  ui.drawerBack.hidden = state.drawer.stack.length < 2;
}

/** Show a drawer view: `push` keeps the previous view one Back click away. */
function showView(view, { push = false } = {}) {
  const drawer = state.drawer;
  if (push && !ui.drawer.hidden) drawer.stack.push(view);
  else drawer.stack = [view];
  openDrawerShell();
  return renderView(view, { loading: true });
}

function openOwner(id, options) {
  return showView({ type: "owner", id }, options);
}

function openDevice(id, options) {
  return showView({ type: "device", id }, options);
}

function openCell({ rat, mcc, mnc, tac, cell_id }, options) {
  return showView({ type: "cell", rat, mcc, mnc, tac, cell_id }, options);
}

/** What each drawer view shows while it loads, asks the API for, and renders. */
const VIEWS = {
  owner: { kicker: "Member", load: (view) => api.ownerDetail(view.id), render: (detail) => renderOwnerDetail(detail) },
  device: {
    kicker: "Pet & collar",
    load: (view) => api.deviceDetail(view.id),
    render: (detail) => renderDeviceDetail(detail),
  },
  cell: { kicker: "Cell tower", load: (view) => api.cellDetail(view), render: (detail) => renderCellDetail(detail) },
};

function reloadDrawer() {
  const view = state.drawer.stack.at(-1);
  return view ? renderView(view, { loading: false }) : Promise.resolve(true);
}

async function renderView(view, { loading }) {
  const request = ++state.drawer.request;
  const { kicker, load, render } = VIEWS[view.type];
  if (loading) {
    setDrawerHeader({ kicker, title: "Loading...", sub: "" });
    ui.drawerBody.replaceChildren(
      h("div", { className: "admin-loading" }, h("span", { className: "spinner" }), "Loading..."),
    );
    ui.drawerBody.scrollTop = 0;
  }
  try {
    const detail = await load(view);
    if (request !== state.drawer.request || ui.drawer.hidden) return true;
    const scroll = ui.drawerBody.scrollTop;
    render(detail);
    if (!loading) ui.drawerBody.scrollTop = scroll;
    return true;
  } catch (error) {
    if (request !== state.drawer.request) return true;
    if (handleAccessError(error)) return error;
    setDrawerHeader({ kicker, title: error.status === 404 ? "Not found" : "Could not load" });
    ui.drawerBody.replaceChildren(
      h(
        "div",
        { className: "admin-error", role: "alert" },
        h("p", {}, describeError(error)),
        error.status === 404
          ? null
          : h(
              "button",
              { type: "button", className: "btn btn--sm", onclick: () => renderView(view, { loading: true }) },
              "Try again",
            ),
      ),
    );
    return error;
  }
}

ui.drawerClose.addEventListener("click", () => closeDrawer());
ui.drawerBackdrop.addEventListener("click", () => closeDrawer());
ui.drawerBack.addEventListener("click", () => {
  if (state.drawer.stack.length < 2) return;
  state.drawer.stack.pop();
  renderView(state.drawer.stack.at(-1), { loading: true });
});

document.addEventListener("keydown", (event) => {
  // A modal <dialog> handles its own Escape (the confirmation sits above the drawer).
  if (event.key !== "Escape" || ui.confirmDialog.open || ui.drawer.hidden) return;
  event.preventDefault();
  closeDrawer();
});

function section(title, ...children) {
  return h(
    "section",
    { className: "drawer-section" },
    h("h3", { className: "drawer-section__title" }, title),
    ...children,
  );
}

/** A definition grid of `[label, value, {wide}?]` entries (values are text or nodes). */
function facts(pairs) {
  return h(
    "dl",
    { className: "facts" },
    pairs
      .filter(Boolean)
      .map(([label, value, { wide = false } = {}]) =>
        h(
          "div",
          { className: wide ? "facts__item facts__item--wide" : "facts__item" },
          h("dt", {}, label),
          h("dd", {}, value === null || value === undefined || value === "" ? "—" : value),
        ),
      ),
  );
}

function actionError() {
  return h("p", { className: "form-error drawer-error", role: "alert", hidden: true });
}

function setActionError(node, message) {
  node.textContent = message ?? "";
  node.hidden = !message;
}

/** Run a drawer action with its button disabled; errors land in `errorNode`. */
async function runAction(button, errorNode, busyLabel, action) {
  if (state.drawer.busy) return;
  state.drawer.busy = true;
  const original = [...button.childNodes];
  button.disabled = true;
  button.replaceChildren(busyLabel);
  setActionError(errorNode, null);
  try {
    await action();
  } catch (error) {
    if (!handleAccessError(error)) {
      setActionError(errorNode, describeError(error));
      showToast(describeError(error), { tone: error.conflict ? "warning" : "danger" });
    }
  } finally {
    state.drawer.busy = false;
    if (button.isConnected) {
      button.disabled = false;
      button.replaceChildren(...original);
    }
  }
}

/** After a support action: reload the drawer, the KPIs and the open tab. */
function afterAction() {
  return Promise.all([reloadDrawer(), loadOverview(), loadTab(state.tab, { silent: true })]);
}

// Member detail -------------------------------------------------------------------------------

const PROVIDER_NAMES = { google: "Google", apple: "Apple" };

/**
 * How a member signs in: one row per linked Google / Apple identity (oldest
 * first), with the provider's email when it differs from the account's (an
 * Apple Private Relay address, say), whether the provider verified it and
 * when it was linked.
 */
function identityList(owner) {
  const identities = (Array.isArray(owner.identities) ? owner.identities : []).filter((identity) =>
    Object.prototype.hasOwnProperty.call(PROVIDER_NAMES, identity?.provider),
  );
  if (identities.length === 0) return h("span", { className: "muted-text" }, "None (local/demo account)");
  return h(
    "ul",
    { className: "identity-list" },
    identities.map((identity) => {
      const name = PROVIDER_NAMES[identity.provider];
      const email = typeof identity.email === "string" && identity.email ? identity.email : null;
      const verified = identity.email_verified === true;
      const emailStatus = email ? (verified ? "verified email" : "email not verified") : "no email shared";
      const linked = identity.created_at ? `linked ${formatDate(identity.created_at)}` : null;
      return h(
        "li",
        {
          className: "identity",
          title: [name, email ? `${email} (${verified ? "verified" : "not verified"})` : "no email shared", linked]
            .filter(Boolean)
            .join(" · "),
        },
        h(
          "span",
          { className: `pill pill--provider pill--${identity.provider}` },
          oauthIcon(identity.provider, { size: 12 }),
          name,
        ),
        email && email !== owner.email ? h("span", { className: "identity__email mono" }, `(${email})`) : null,
        h(
          "span",
          { className: verified ? "identity__meta" : "identity__meta identity__meta--warning" },
          [emailStatus, linked].filter(Boolean).join(" · "),
        ),
      );
    }),
  );
}

function renderOwnerDetail(owner) {
  const isSelf = owner.id === state.me?.id;
  setDrawerHeader({ kicker: isSelf ? "Member · you" : "Member", title: owner.display_name, sub: owner.email });

  const roleError = actionError();
  const promote = owner.role !== "admin";
  const roleButton = h(
    "button",
    { type: "button", className: promote ? "btn btn--primary" : "btn btn--danger-ghost" },
    icon(promote ? "shieldCheck" : "shieldX"),
    promote ? "Promote to admin" : "Demote to owner",
  );
  roleButton.addEventListener("click", async () => {
    const confirmed = await confirmAction({
      title: promote ? `Promote ${owner.display_name}?` : `Demote ${owner.display_name}?`,
      message: promote
        ? `${owner.email} gets full platform admin access: every member's account, exact collar positions, and the support actions. The change is recorded in the audit log.`
        : `${owner.email} loses platform admin access and keeps a regular owner account. The change is recorded in the audit log.`,
      confirmLabel: promote ? "Promote to admin" : "Demote to owner",
      tone: promote ? "primary" : "danger",
      warning:
        !promote && isSelf ? "This is your own account: you lose access to this console as soon as it is saved." : null,
    });
    if (!confirmed) return;
    await runAction(roleButton, roleError, promote ? "Promoting..." : "Demoting...", async () => {
      const result = await api.setOwnerRole(owner.id, promote ? "admin" : "owner");
      const updated = result.owner;
      if (isSelf && updated.role !== "admin") {
        showForbidden(updated);
        showToast("You are no longer a platform admin.", { tone: "warning" });
        return;
      }
      showToast(
        updated.role === "admin"
          ? `${updated.display_name} is now a platform admin.`
          : `${updated.display_name} is now a regular owner.`,
        { tone: "success" },
      );
      await afterAction();
    });
  });

  const revokeError = actionError();
  const revokeButton = h(
    "button",
    { type: "button", className: "btn btn--danger-ghost" },
    icon("logout"),
    "Revoke all sessions",
  );
  revokeButton.addEventListener("click", async () => {
    const confirmed = await confirmAction({
      title: `Sign ${owner.display_name} out everywhere?`,
      message: `Deletes every session of ${owner.email} (${plural(owner.active_session_count, "active session")}): each browser and script using one gets 401 at its next request. They will need to sign in again. The action is recorded in the audit log.`,
      confirmLabel: "Revoke all sessions",
      warning: isSelf ? "This is your own account: this console signs out too." : null,
    });
    if (!confirmed) return;
    await runAction(revokeButton, revokeError, "Revoking...", async () => {
      const result = await api.revokeOwnerSessions(owner.id);
      if (isSelf) {
        showSignIn({ message: `You revoked your own ${plural(result.revoked_sessions, "session")}: sign in again.` });
        return;
      }
      showToast(`Signed ${owner.display_name} out everywhere: ${plural(result.revoked_sessions, "session")} revoked.`, {
        tone: "success",
      });
      await afterAction();
    });
  });

  const devices = Array.isArray(owner.devices) ? owner.devices : [];
  ui.drawerBody.replaceChildren(
    h(
      "div",
      { className: "drawer-badges" },
      rolePill(owner.role),
      owner.community_handle
        ? pill(`Handle: ${owner.community_handle}`, "muted")
        : pill("No community handle", "muted"),
      owner.lost_device_count > 0
        ? pill(`${count(owner.lost_device_count)} lost`, "lost", { iconName: "siren" })
        : null,
    ),
    section(
      "Account",
      facts([
        ["Pets", count(owner.device_count)],
        ["Lost now", count(owner.lost_device_count)],
        ["Active sessions", count(owner.active_session_count)],
        ["Unacked alerts", count(owner.unacknowledged_alerts_count)],
        ["Last fix", timeCell(owner.last_seen_at, { never: "Never" })],
        [
          "Latest session expires",
          owner.latest_session_expires_at ? fmt.formatTime(owner.latest_session_expires_at) : "No session",
        ],
        ["Webhooks", `${count(owner.active_webhooks_count)} active of ${count(owner.webhooks_count)}`],
        ["Push subscriptions", count(owner.push_subscriptions_count)],
        ["Registered", fmt.formatTime(owner.created_at)],
        ["Sign-in providers", identityList(owner), { wide: true }],
        ["Member id", h("span", { className: "mono" }, owner.id), { wide: true }],
      ]),
    ),
    section(
      `Pets (${count(devices.length)})`,
      devices.length === 0
        ? h("p", { className: "drawer-empty" }, "No collars registered.")
        : dataTable({
            caption: `${owner.display_name}'s pets`,
            rows: devices,
            onRowClick: (device) => openDevice(device.id, { push: true }),
            rowClass: (device) => (device.is_lost ? "is-lost" : ""),
            columns: [
              {
                label: "Pet",
                className: "col-main",
                render: (d) =>
                  stack(
                    linkButton(d.name, () => openDevice(d.id, { push: true })),
                    d.hardware_id,
                    { mono: true },
                  ),
              },
              {
                label: "Status",
                render: (d) =>
                  h(
                    "span",
                    { className: "cell-inline" },
                    d.is_lost ? lostPill() : null,
                    statusPill(d.operational_status),
                  ),
              },
              { label: "Battery", render: (d) => tierPill(d.battery_tier) },
              {
                label: "Last fix",
                className: "col-time",
                render: (d) => timeCell(d.last_location?.recorded_at, { never: "Never" }),
              },
            ],
          }),
    ),
    section(
      "Support actions",
      h(
        "div",
        { className: "drawer-action" },
        h(
          "div",
          { className: "drawer-action__text" },
          h("strong", {}, promote ? "Grant platform admin" : "Remove platform admin"),
          h(
            "span",
            {},
            promote
              ? "Admins see every member and collar and can run these support actions."
              : "The last remaining admin cannot be demoted (409).",
          ),
        ),
        roleButton,
      ),
      roleError,
      h(
        "div",
        { className: "drawer-action" },
        h(
          "div",
          { className: "drawer-action__text" },
          h("strong", {}, "Force sign-out"),
          h("span", {}, "For a lost phone or a compromised account. They will need to sign in again."),
        ),
        revokeButton,
      ),
      revokeError,
    ),
  );
}

// Device inspector -------------------------------------------------------------------------------

function metric(value, unit, digits = 1) {
  return fmt.isFiniteNumber(value) ? `${value.toFixed(digits)} ${unit}` : "—";
}

function zoneShape(zone) {
  if (zone.shape === "circle") return `Circle · ${metric(zone.radius_m, "m", 0)} radius`;
  const vertices = Array.isArray(zone.vertices) ? Math.max(0, zone.vertices.length - 1) : 0;
  return `Polygon · ${plural(vertices, "vertex", "vertices")}`;
}

function renderDeviceDetail(device) {
  setDrawerHeader({
    kicker: device.is_lost ? "Pet & collar · LOST" : "Pet & collar",
    title: device.name,
    sub: device.hardware_id,
  });
  const telemetry = device.latest_telemetry;
  const config = device.config ?? {};
  const location = device.last_location;

  // Lost report and the "Clear lost report" support action.
  let lostSection = null;
  if (device.is_lost) {
    const clearError = actionError();
    const clearButton = h(
      "button",
      { type: "button", className: "btn btn--danger" },
      icon("check"),
      "Clear lost report",
    );
    clearButton.addEventListener("click", async () => {
      const owner = device.owner ? `${device.owner.display_name} (${device.owner.email})` : "its owner";
      const confirmed = await confirmAction({
        title: `Clear ${device.name}'s lost report?`,
        message: `Marks ${device.name} as found on behalf of ${owner}: other owners stop seeing its exact position, the collar returns to normal tracking if the report switched it to Live, and the owner's map updates live. The action is recorded in the audit log.`,
        confirmLabel: "Clear lost report",
      });
      if (!confirmed) return;
      await runAction(clearButton, clearError, "Clearing...", async () => {
        const result = await api.clearDeviceLost(device.id);
        showToast(
          result.changed
            ? `Lost report cleared: ${device.name} is marked found.`
            : `${device.name} was no longer reported lost: nothing changed.`,
          { tone: result.changed ? "success" : "info" },
        );
        await Promise.all([
          afterAction(),
          state.fleet.loaded && state.tab !== "map" ? loadFleet({ silent: true }) : null,
        ]);
      });
    });
    lostSection = h(
      "div",
      {},
      h(
        "div",
        { className: "drawer-lost" },
        h("span", { className: "drawer-lost__pulse", "aria-hidden": "true" }),
        h(
          "div",
          { className: "drawer-lost__text" },
          h("strong", {}, "Reported lost"),
          h(
            "span",
            {},
            `Since ${device.lost_since ? fmt.formatTime(device.lost_since) : "—"} · expires ${device.lost_expires_at ? fmt.formatTime(device.lost_expires_at) : "—"}`,
          ),
        ),
        clearButton,
      ),
      clearError,
    );
  }

  const ownerSection = device.owner
    ? h(
        "div",
        { className: "drawer-owner" },
        avatar(device.owner.display_name),
        stack(device.owner.display_name, device.owner.email),
        device.owner.role ? rolePill(device.owner.role) : null,
        h(
          "button",
          { type: "button", className: "btn btn--sm", onclick: () => openOwner(device.owner.id, { push: true }) },
          icon("users"),
          "Open member",
        ),
      )
    : h("p", { className: "drawer-empty" }, "Legacy collar registered before owner accounts: no owner can see it.");

  const zones = Array.isArray(device.safe_zones) ? device.safe_zones : [];
  const alerts = Array.isArray(device.recent_alerts) ? device.recent_alerts : [];
  const deliveries = Array.isArray(device.recent_deliveries) ? device.recent_deliveries : [];

  // `h` drops null children (`replaceChildren` would print them).
  ui.drawerBody.replaceChildren(
    h(
      "div",
      { className: "drawer-content" },
      h(
        "div",
        { className: "drawer-badges" },
        device.is_lost ? lostPill() : null,
        statusPill(device.operational_status),
        pill(
          `Battery ${TIER_LABEL[device.battery_tier] ?? device.battery_tier}`,
          device.battery_tier === "normal" ? "muted" : device.battery_tier,
        ),
        pill(
          `${MODE_LABEL[device.tracking_mode] ?? device.tracking_mode} mode`,
          device.tracking_mode === "live" ? "live" : "muted",
        ),
        pill(
          device.map_visibility === "private"
            ? "Private"
            : `${VISIBILITY_LABEL[device.map_visibility] ?? device.map_visibility} · ${device.approximate_location ? "~150 m" : "exact"}`,
          "muted",
        ),
        device.has_token
          ? null
          : pill("No collar token", "stale", { title: "Legacy collar: its uploads are refused until a token is issued" }),
      ),
      lostSection,
      section("Owner", ownerSection),
      section(
        "Last position",
        location
          ? h(
              "div",
              { className: "drawer-location" },
              facts([
                [
                  "Coordinates",
                  h("span", { className: "mono" }, fmt.formatLatLng(location.latitude, location.longitude)),
                ],
                [
                  "Recorded",
                  h("span", {}, fmt.formatTime(location.recorded_at), " · ", fmt.formatAgo(location.recorded_at)),
                ],
              ]),
              h(
                "button",
                { type: "button", className: "btn btn--soft btn--sm", onclick: () => showOnMap(device) },
                icon("focus"),
                "Show on fleet map",
              ),
            )
          : h("p", { className: "drawer-empty" }, "This collar has never reported a fix."),
      ),
      section(
        "Latest telemetry",
        telemetry
          ? facts([
              ["Battery", fmt.isFiniteNumber(telemetry.battery_pct) ? `${telemetry.battery_pct}%` : "—"],
              ["Signal", fmt.isFiniteNumber(telemetry.signal_rssi) ? `${telemetry.signal_rssi} dBm` : "—"],
              ["Accuracy", fmt.isFiniteNumber(telemetry.accuracy_m) ? `±${telemetry.accuracy_m.toFixed(1)} m` : "—"],
              [
                "Speed",
                fmt.isFiniteNumber(telemetry.speed_mps)
                  ? `${telemetry.speed_mps.toFixed(1)} m/s (${fmt.formatKmh(telemetry.speed_mps)})`
                  : "—",
              ],
              ["Altitude", metric(telemetry.altitude_m, "m")],
              ["Received", fmt.formatTime(telemetry.received_at)],
            ])
          : h("p", { className: "drawer-empty" }, "No telemetry stored yet."),
      ),
      section(
        "Tracking configuration",
        facts([
          ["Config version", count(config.config_version)],
          ["Mode", MODE_LABEL[config.tracking_mode] ?? config.tracking_mode],
          ["Normal interval", fmt.formatInterval(config.normal_interval_s)],
          ["Live interval", fmt.formatInterval(config.live_interval_s)],
          ["Eco interval", fmt.formatInterval(config.eco_interval_s)],
          ["Stationary max", fmt.formatInterval(config.stationary_max_interval_s)],
          ["Stationary radius", metric(config.stationary_radius_m, "m", 0)],
          [
            "GNSS timeout warm / cold",
            `${fmt.formatInterval(config.gnss_timeout_warm_s)} / ${fmt.formatInterval(config.gnss_timeout_cold_s)}`,
          ],
          ["Batches per wake", count(config.max_batches_per_wake)],
          ["Registered", fmt.formatTime(device.created_at)],
        ]),
      ),
      section(
        `Safe zones (${count(zones.length)})`,
        zones.length === 0
          ? h("p", { className: "drawer-empty" }, "No safe zones.")
          : h(
              "ul",
              { className: "drawer-list" },
              zones.map((zone) =>
                h(
                  "li",
                  { className: "drawer-list__item" },
                  stack(zone.name, zoneShape(zone)),
                  zone.active ? pill("Active", "online") : pill("Paused", "muted"),
                ),
              ),
            ),
      ),
      section(
        `Recent alerts (${count(alerts.length)})`,
        alerts.length === 0
          ? h("p", { className: "drawer-empty" }, "No alerts.")
          : h(
              "ul",
              { className: "drawer-list" },
              alerts.map((alert) =>
                h(
                  "li",
                  { className: "drawer-list__item" },
                  stack(
                    ALERT_LABEL[alert.alert_type] ?? alert.alert_type,
                    `${alert.message ?? ""}${alert.message ? " · " : ""}${fmt.formatTime(alert.recorded_at)}`,
                  ),
                  alert.acknowledged_at
                    ? pill("Acknowledged", "muted", { title: fmt.formatTime(alert.acknowledged_at) })
                    : pill("Unacknowledged", "stale"),
                ),
              ),
            ),
      ),
      section(
        `Recent deliveries (${count(deliveries.length)})`,
        deliveries.length === 0
          ? h("p", { className: "drawer-empty" }, "No deliveries (the owner has no webhook or push subscription).")
          : h(
              "ul",
              { className: "drawer-list" },
              deliveries.map((delivery) =>
                h(
                  "li",
                  { className: "drawer-list__item" },
                  stack(
                    `${CHANNEL_LABEL[delivery.channel] ?? delivery.channel} · ${ALERT_LABEL[delivery.alert_type] ?? delivery.alert_type}`,
                    [
                      `${count(delivery.attempts)}/${count(delivery.max_attempts)} attempts`,
                      Number.isFinite(delivery.last_status_code) ? `HTTP ${delivery.last_status_code}` : null,
                      delivery.last_error,
                      fmt.formatTime(delivery.created_at),
                    ]
                      .filter(Boolean)
                      .join(" · "),
                  ),
                  h(
                    "span",
                    { className: "cell-inline" },
                    deliveryPill(delivery.status),
                    delivery.status === "dead_letter" ? retryButton(delivery, () => afterAction()) : null,
                  ),
                ),
              ),
            ),
      ),
      h("p", { className: "drawer-foot mono" }, `Device id ${device.id}`),
    ),
  );
}

// Cell detail -----------------------------------------------------------------------------------

const SIGNAL_ROWS = [
  ["rsrp", "RSRP", "dBm"],
  ["rsrq", "RSRQ", "dB"],
  ["rssi", "RSSI", "dBm"],
  ["sinr", "SINR", "dB"],
];

/** A button that copies `text` and says so for two seconds. */
function copyButton(label, text) {
  const button = h("button", { type: "button", className: "btn btn--sm" }, icon("copy"), label);
  button.addEventListener("click", async () => {
    const copied = await copyText(text);
    button.replaceChildren(icon(copied ? "check" : "x"), copied ? "Copied" : "Could not copy");
    setTimeout(() => button.replaceChildren(icon("copy"), label), 2000);
  });
  return button;
}

/** How many neighbor cells an observation carried; their channels are in the title. */
function neighborCount(neighbors) {
  if (!Array.isArray(neighbors) || neighbors.length === 0) return h("span", { className: "muted-text" }, "—");
  const title = neighbors
    .map((n) => `PCI ${n.pci} · EARFCN ${n.earfcn}${fmt.isFiniteNumber(n.rsrp) ? ` · RSRP ${n.rsrp} dBm` : ""}`)
    .join("\n");
  return pill(count(neighbors.length), "muted", { title });
}

function coverageSection(cell) {
  if (!isLocated(cell)) {
    return h("p", { className: "drawer-empty" }, "No observation of this cell has a stored GNSS fix.");
  }
  const coordinates = fmt.formatLatLng(cell.centroid_lat, cell.centroid_lng);
  return h(
    "div",
    { className: "drawer-location" },
    facts([
      ["GNSS fixes", `${count(cell.gnss_samples)} of ${plural(cell.observations_count, "observation")}`],
      ["Spread radius", `~${fmt.formatDistance(cell.spread_radius_m)}`],
      ["Centroid", h("span", { className: "mono" }, coordinates), { wide: true }],
    ]),
    h(
      "p",
      { className: "drawer-note" },
      "Where collars were while on this cell, weighted by RSRP: not the position of its antenna.",
    ),
    h(
      "div",
      { className: "drawer-actions" },
      copyButton("Copy coordinates", coordinates),
      h(
        "button",
        { type: "button", className: "btn btn--soft btn--sm", onclick: () => showCellOnMap(cell) },
        icon("focus"),
        "Show on map",
      ),
    ),
  );
}

function renderCellDetail({ cell, devices, observations }) {
  setDrawerHeader({
    kicker: `Cell tower · ${ratLabel(cell.rat)}`,
    title: `Cell ${cell.cell_id}`,
    sub: `MCC ${cell.mcc} · MNC ${cell.mnc} · TAC ${cell.tac} (0x${cell.tac.toString(16).toUpperCase().padStart(4, "0")})`,
  });
  ui.drawerBody.replaceChildren(
    h(
      "div",
      { className: "drawer-content" },
      h(
        "div",
        { className: "drawer-badges" },
        pill(ratLabel(cell.rat), "info"),
        cell.band ? pill(`Band ${cell.band}`, "muted") : null,
        rsrpPill(cell.rsrp.avg, { named: true }),
        pill(plural(cell.observations_count, "observation"), "muted"),
      ),
      section(
        "Identity and radio",
        facts([
          ["eNodeB ID", cell.enodeb_id === null ? "—" : String(cell.enodeb_id)],
          ["Sector", cell.sector_id === null ? "—" : String(cell.sector_id)],
          ["Band", cell.band],
          ["EARFCN", numberList(cell.earfcns, 8)],
          ["PCI", numberList(cell.pcis, 8)],
          ["With neighbor cells", `${count(cell.neighbors_observations)} of ${count(cell.observations_count)}`],
          ["First seen", fmt.formatTime(cell.first_seen_at)],
          ["Last seen", h("span", {}, fmt.formatTime(cell.last_seen_at), " · ", fmt.formatAgo(cell.last_seen_at))],
        ]),
      ),
      section(
        "Signal",
        dataTable({
          caption: `Signal of cell ${cell.cell_id}`,
          rows: SIGNAL_ROWS,
          columns: [
            { label: "Metric", render: ([, label, unit]) => stack(label, unit) },
            { label: "Min", className: "col-num", render: ([key]) => signalValue(cell[key].min) },
            { label: "Avg", className: "col-num", render: ([key]) => signalValue(cell[key].avg) },
            { label: "Max", className: "col-num", render: ([key]) => signalValue(cell[key].max) },
          ],
        }),
      ),
      section("Estimated coverage", coverageSection(cell)),
      section(
        `Collars seen on this cell (${count(devices.length)})`,
        h(
          "div",
          { className: "drawer-scroll" },
          dataTable({
            caption: `Collars seen on cell ${cell.cell_id}`,
            rows: devices,
            onRowClick: (device) => openDevice(device.id, { push: true }),
            columns: [
              {
                label: "Collar",
                render: (d) =>
                  stack(
                    linkButton(d.name, () => openDevice(d.id, { push: true }), { title: "Open the device inspector" }),
                    d.hardware_id,
                    { mono: true },
                  ),
              },
              {
                label: "Owner",
                render: (d) =>
                  ownerLabel(d.owner_id ? { display_name: d.owner_name, email: d.owner_email } : null),
              },
              { label: "Obs.", className: "col-num", render: (d) => count(d.observations_count) },
              { label: "Avg RSRP", render: (d) => rsrpPill(d.avg_rsrp) },
              { label: "Last seen", className: "col-time", render: (d) => timeCell(d.last_seen_at) },
            ],
          }),
        ),
      ),
      section(
        observations.length < cell.observations_count
          ? `Recent observations (newest ${count(observations.length)} of ${count(cell.observations_count)})`
          : `Recent observations (${count(observations.length)})`,
        h(
          "div",
          { className: "drawer-scroll" },
          dataTable({
            caption: `Recent observations of cell ${cell.cell_id}`,
            rows: observations,
            columns: [
              { label: "Observed", className: "col-time", render: (o) => timeCell(o.observed_at) },
              {
                label: "Collar",
                render: (o) => linkButton(o.device_name, () => openDevice(o.device_id, { push: true })),
              },
              { label: "PCI", className: "col-num", render: (o) => signalValue(o.pci) },
              {
                label: "RSRP / RSRQ / RSSI / SINR",
                className: "col-num",
                render: (o) => [o.rsrp, o.rsrq, o.rssi, o.sinr].map(signalValue).join(" / "),
              },
              { label: "Neighbors", render: (o) => neighborCount(o.neighbors) },
              {
                label: "GNSS",
                render: (o) =>
                  fmt.isFiniteNumber(o.latitude) && fmt.isFiniteNumber(o.longitude)
                    ? stack(
                        h("span", { className: "mono" }, fmt.formatLatLng(o.latitude, o.longitude, 5)),
                        fmt.isFiniteNumber(o.accuracy_m) ? `±${o.accuracy_m.toFixed(1)} m` : null,
                      )
                    : h("span", { className: "muted-text" }, "No GNSS"),
              },
            ],
          }),
        ),
      ),
    ),
  );
}

// Start -------------------------------------------------------------------------------------------

boot();
