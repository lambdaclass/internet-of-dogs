// Interactive safe zone editor on the map.
//
// Create: click the map to drop a draggable center pin with a live preview
// circle, then tune the name and radius in the floating card and save.
// Edit: the same card and preview, pre-filled with an existing zone.
//
// The editor only talks to the map and its own DOM; persisting the zone is
// delegated to `onSave`, which should reject with an Error whose message is
// shown inline.

import { h } from "./dom.js";
import { formatDistance, formatLatLng } from "./format.js";

export const RADIUS_SLIDER_MIN_M = 25;
export const RADIUS_SLIDER_MAX_M = 2000;
export const MAX_RADIUS_M = 100_000;
export const DEFAULT_RADIUS_M = 150;

const round = (value, digits) => Number(value.toFixed(digits));
const clamp = (value, min, max) => Math.min(max, Math.max(min, value));

// The " (Esc to cancel)" hint is a separate static span, hidden on touch layouts.
const BANNER_PLACE = "Click on the map to place the safe zone center";
const BANNER_MOVE = "Drag the pin or click elsewhere to move the center";

function pinIcon(color) {
  // DivIcon content is a DOM node, never an HTML string.
  const pin = h("div", { className: "zone-pin" }, h("span", { className: "zone-pin__dot", style: { background: color } }));
  return L.divIcon({ className: "zone-pin-icon", html: pin, iconSize: [30, 30], iconAnchor: [15, 15] });
}

/**
 * @param {object} options
 * @param {L.Map} options.map
 * @param {object} options.elements DOM nodes of the banner and editor card.
 * @param {(request: {mode, deviceId, zoneId, payload}) => Promise<void>} options.onSave
 * @param {(session: object|null, closed?: object) => void} [options.onChange]
 */
export function createZoneEditor({ map, elements: el, onSave, onChange }) {
  let session = null;

  function setError(message) {
    el.error.textContent = message ?? "";
    el.error.hidden = !message;
  }

  function renderBanner() {
    if (!session) {
      el.banner.hidden = true;
      return;
    }
    el.banner.hidden = false;
    el.banner.classList.toggle("draw-banner--placed", Boolean(session.center));
    el.bannerText.textContent = session.center ? BANNER_MOVE : BANNER_PLACE;
    el.useCenter.hidden = Boolean(session.center);
  }

  function renderCard() {
    if (!session) {
      el.card.hidden = true;
      return;
    }
    el.card.hidden = !session.center;
    const saving = session.saving;
    el.name.disabled = saving;
    el.radius.disabled = saving;
    el.range.disabled = saving;
    el.cancelCard.disabled = saving;
    el.save.disabled = saving;
    el.save.textContent = saving
      ? "Saving..."
      : session.mode === "create"
        ? "Save zone"
        : "Save changes";
    el.card.setAttribute("aria-busy", String(saving));
  }

  function renderCoords() {
    el.coords.textContent = session?.center
      ? formatLatLng(session.center.lat, session.center.lng)
      : "—";
  }

  function renderRangeFill() {
    const value = Number(el.range.value);
    const pct = ((value - RADIUS_SLIDER_MIN_M) / (RADIUS_SLIDER_MAX_M - RADIUS_SLIDER_MIN_M)) * 100;
    el.range.style.setProperty("--fill", `${clamp(pct, 0, 100)}%`);
    el.rangeValue.textContent = formatDistance(session ? session.radius : value);
  }

  function setRadius(radius, { fromSlider = false, fromNumber = false } = {}) {
    if (!session) return;
    session.radius = radius;
    session.radiusInvalid = false;
    el.radius.removeAttribute("aria-invalid");
    if (!fromNumber) el.radius.value = String(Math.round(radius));
    if (!fromSlider) el.range.value = String(clamp(Math.round(radius), RADIUS_SLIDER_MIN_M, RADIUS_SLIDER_MAX_M));
    session.circle?.setRadius(radius);
    renderRangeFill();
  }

  function setCenter(latlng) {
    if (!session) return;
    session.center = latlng;
    if (!session.marker) {
      session.circle = L.circle(latlng, {
        radius: session.radius,
        pane: "editor",
        color: session.color,
        fillColor: session.color,
        fillOpacity: 0.16,
        weight: 2.5,
        dashArray: "8 6",
        interactive: false,
      }).addTo(map);
      const marker = L.marker(latlng, {
        draggable: true,
        autoPan: true,
        keyboard: true,
        title: "Drag to move the zone center",
        alt: "Safe zone center",
        icon: pinIcon(session.color),
        zIndexOffset: 1000,
      }).addTo(map);
      marker.on("drag", (event) => {
        if (!session) return;
        session.center = event.target.getLatLng();
        session.circle.setLatLng(session.center);
        renderCoords();
      });
      marker.on("dragend", (event) => {
        if (!session) return;
        session.center = event.target.getLatLng().wrap();
        renderCoords();
        renderBanner();
      });
      session.marker = marker;
    } else {
      session.marker.setLatLng(latlng);
      session.circle.setLatLng(latlng);
    }
    renderCoords();
    renderBanner();
    renderCard();
  }

  function onMapClick(event) {
    if (!session || session.saving) return;
    const firstPlacement = !session.center;
    setCenter(event.latlng.wrap());
    setError(null);
    if (firstPlacement) el.name.focus({ preventScroll: true });
  }

  /**
   * Start editing.
   * @param {object} options
   * @param {"create"|"edit"} options.mode
   * @param {string} options.deviceId
   * @param {string} options.deviceName
   * @param {string} options.color
   * @param {object} [options.zone] Existing zone when editing.
   * @param {string} [options.suggestedName] Default name when creating.
   */
  function open({ mode, deviceId, deviceName, color, zone = null, suggestedName = "" }) {
    close();
    session = {
      mode,
      deviceId,
      zoneId: zone?.id ?? null,
      original: zone,
      color,
      center: null,
      radius: DEFAULT_RADIUS_M,
      radiusInvalid: false,
      saving: false,
      marker: null,
      circle: null,
    };
    map.getContainer().classList.add("map--drawing");
    map.on("click", onMapClick);

    el.title.textContent = mode === "create" ? "New safe zone" : "Edit safe zone";
    el.device.textContent = deviceName;
    el.name.value = zone?.name ?? suggestedName;
    setRadius(zone && zone.radius_m > 0 ? zone.radius_m : DEFAULT_RADIUS_M);
    setError(null);

    if (zone) {
      setCenter(L.latLng(zone.center_lat, zone.center_lng));
      map.fitBounds(session.circle.getBounds(), { padding: [80, 80], maxZoom: 17 });
    }
    renderCoords();
    renderBanner();
    renderCard();
    onChange?.(session);
  }

  function close() {
    if (!session) return;
    const closed = session;
    session = null;
    closed.marker?.remove();
    closed.circle?.remove();
    map.off("click", onMapClick);
    map.getContainer().classList.remove("map--drawing");
    setError(null);
    renderBanner();
    renderCard();
    onChange?.(null, closed);
  }

  async function save(event) {
    event.preventDefault();
    if (!session || session.saving) return;
    const name = el.name.value.trim();
    if (!session.center) {
      setError("Click on the map to place the zone center first.");
      return;
    }
    if (!name) {
      setError("Give the safe zone a name.");
      el.name.focus();
      return;
    }
    if (session.radiusInvalid || !(session.radius > 0 && session.radius <= MAX_RADIUS_M)) {
      setError(`Radius must be greater than 0 and at most ${MAX_RADIUS_M.toLocaleString("en-US")} m.`);
      el.radius.focus();
      return;
    }

    const center = session.center.wrap();
    const full = {
      name,
      center_lat: round(center.lat, 6),
      center_lng: round(center.lng, 6),
      radius_m: round(session.radius, 1),
    };
    let payload = full;
    if (session.mode === "edit" && session.original) {
      const original = session.original;
      payload = {};
      if (name !== original.name) payload.name = name;
      if (
        Math.abs(full.center_lat - original.center_lat) > 1e-7 ||
        Math.abs(full.center_lng - original.center_lng) > 1e-7
      ) {
        payload.center_lat = full.center_lat;
        payload.center_lng = full.center_lng;
      }
      if (Math.abs(full.radius_m - original.radius_m) >= 0.05) payload.radius_m = full.radius_m;
      if (Object.keys(payload).length === 0) {
        close();
        return;
      }
    }

    const current = session;
    current.saving = true;
    setError(null);
    renderCard();
    try {
      await onSave({ mode: current.mode, deviceId: current.deviceId, zoneId: current.zoneId, payload });
      if (session === current) close();
    } catch (error) {
      if (session !== current) return;
      current.saving = false;
      setError(error?.message || "Could not save the safe zone.");
      renderCard();
    }
  }

  // Wiring ---------------------------------------------------------------------

  el.range.addEventListener("input", () => {
    if (!session) return;
    setRadius(Number(el.range.value), { fromSlider: true });
    setError(null);
  });

  el.radius.addEventListener("input", () => {
    if (!session) return;
    const raw = el.radius.value.trim();
    const radius = Number(raw);
    if (raw === "" || !Number.isFinite(radius) || radius <= 0 || radius > MAX_RADIUS_M) {
      session.radiusInvalid = true;
      el.radius.setAttribute("aria-invalid", "true");
      setError(`Radius must be greater than 0 and at most ${MAX_RADIUS_M.toLocaleString("en-US")} m.`);
      return;
    }
    setRadius(radius, { fromNumber: true });
    setError(null);
  });

  // When a radius is committed (typed, or the slider released), make sure the
  // whole circle is visible.
  const revealCircle = () => {
    if (!session?.circle || session.radiusInvalid) return;
    const bounds = session.circle.getBounds();
    if (!map.getBounds().contains(bounds)) map.fitBounds(bounds, { padding: [60, 60], maxZoom: 17 });
  };
  el.radius.addEventListener("change", revealCircle);
  el.range.addEventListener("change", revealCircle);

  el.form.addEventListener("submit", save);
  el.cancelCard.addEventListener("click", close);
  el.cancel.addEventListener("click", close);
  el.useCenter.addEventListener("click", () => {
    if (!session) return;
    setCenter(map.getCenter().wrap());
    el.name.focus({ preventScroll: true });
  });

  return {
    open,
    close,
    isActive: () => session !== null,
    get deviceId() {
      return session?.deviceId ?? null;
    },
    get zoneId() {
      return session?.zoneId ?? null;
    },
    /** True while the given zone is open in the editor. */
    isEditing: (deviceId, zoneId) =>
      session !== null && session.deviceId === deviceId && session.zoneId === zoneId,
  };
}
