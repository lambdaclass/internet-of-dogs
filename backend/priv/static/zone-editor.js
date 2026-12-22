// Interactive safe zone editor on the map.
//
// Circle: click the map to drop a draggable center pin with a live preview
// circle, then tune the name and radius in the floating card and save.
// Polygon: click the map to add points. Each point is a draggable handle and
// the preview follows every change; clicking the first point, pressing
// "Close shape" or saving closes the ring. Once closed, "+" handles between
// points insert new ones, and right-clicking a point removes it. The outline
// turns red with an inline message while it is not a valid zone (it crosses
// itself, or has no area), and such a shape is never submitted.
// Edit: the same card and preview, pre-filled with an existing zone. The
// shape is chosen on creation and locked afterwards.
// While POLYGON_DRAWING_ENABLED is false, new zones are circles only: the
// shape selector is hidden and cannot switch to polygon. Existing polygon
// zones still open, edit and save as before.
//
// The editor only talks to the map and its own DOM; persisting the zone is
// delegated to `onSave`, which should reject with an Error whose message is
// shown inline (for example the server's 400 message).

import { h } from "./dom.js";
import { formatDistance, formatLatLng } from "./format.js";
import * as poly from "./polygon.js";

export const RADIUS_SLIDER_MIN_M = 25;
export const RADIUS_SLIDER_MAX_M = 2000;
export const MAX_RADIUS_M = 100_000;
export const DEFAULT_RADIUS_M = 150;

/**
 * Whether new safe zones can be drawn as polygons. Turned off for now; set to
 * true to bring back the Circle | Polygon selector (renderShape unhides it).
 */
export const POLYGON_DRAWING_ENABLED = false;

const INVALID_COLOR = "#dc2626";

const round = (value, digits) => Number(value.toFixed(digits));
const clamp = (value, min, max) => Math.min(max, Math.max(min, value));

// The " (Esc to cancel)" hint is a separate static span, hidden on touch layouts.
const BANNER = {
  circlePlace: "Click on the map to place the safe zone center",
  circleMove: "Drag the pin or click elsewhere to move the center",
  polygonFirst: "Click on the map to add the first point of the zone",
  polygonMore: `Click to add more points (at least ${poly.MIN_POINTS})`,
  polygonClose: "Click the first point or press Close shape to finish",
  polygonClosed: "Drag points to adjust, click + to add a point, right-click a point to remove it",
};

function pinIcon(color) {
  // DivIcon content is a DOM node, never an HTML string.
  const pin = h("div", { className: "zone-pin" }, h("span", { className: "zone-pin__dot", style: { background: color } }));
  return L.divIcon({ className: "zone-pin-icon", html: pin, iconSize: [30, 30], iconAnchor: [15, 15] });
}

function vertexIcon(color, { first, closable }) {
  const classes = ["zone-vertex"];
  if (first) classes.push("zone-vertex--first");
  if (closable) classes.push("zone-vertex--closable");
  const node = h("div", { className: classes.join(" "), style: { borderColor: color } });
  return L.divIcon({ className: "zone-vertex-icon", html: node, iconSize: [18, 18], iconAnchor: [9, 9] });
}

function midpointIcon() {
  const node = h("div", { className: "zone-midpoint" }, "+");
  return L.divIcon({ className: "zone-vertex-icon", html: node, iconSize: [16, 16], iconAnchor: [8, 8] });
}

/** Move `latlng`'s longitude by multiples of 360 to within 180 degrees of `reference`. */
function nearLongitude(latlng, reference) {
  let lng = latlng.lng;
  while (lng - reference > 180) lng -= 360;
  while (lng - reference < -180) lng += 360;
  return L.latLng(latlng.lat, lng);
}

/**
 * @param {object} options
 * @param {L.Map} options.map
 * @param {object} options.elements DOM nodes of the banner and editor card.
 * @param {boolean} [options.enabled] When false, `open` does nothing.
 * @param {(request: {mode, deviceId, zoneId, payload}) => Promise<void>} options.onSave
 * @param {(session: object|null, closed?: object) => void} [options.onChange]
 */
export function createZoneEditor({ map, elements: el, enabled = true, onSave, onChange }) {
  let session = null;

  function setError(message) {
    el.error.textContent = message ?? "";
    el.error.hidden = !message;
  }

  const isPolygon = () => session?.shape === "polygon";

  // Rendering ----------------------------------------------------------------------

  function renderBanner() {
    if (!session) {
      el.banner.hidden = true;
      return;
    }
    el.banner.hidden = false;
    let text;
    let placed;
    if (isPolygon()) {
      const count = session.vertices.length;
      placed = session.closed;
      if (session.closed) text = BANNER.polygonClosed;
      else if (count === 0) text = BANNER.polygonFirst;
      else if (count < poly.MIN_POINTS) text = BANNER.polygonMore;
      else text = BANNER.polygonClose;
    } else {
      placed = Boolean(session.center);
      text = placed ? BANNER.circleMove : BANNER.circlePlace;
    }
    el.banner.classList.toggle("draw-banner--placed", placed);
    el.bannerText.textContent = text;
    // Keyboard and touch users can place points without aiming a click.
    el.useCenter.textContent = isPolygon() ? "Add point at map center" : "Use map center";
    el.useCenter.hidden = isPolygon() ? session.closed : Boolean(session.center);
  }

  function renderShape() {
    if (!session) return;
    const polygon = isPolygon();
    for (const button of el.shapeButtons) {
      const pressed = button.dataset.shape === session.shape;
      button.setAttribute("aria-pressed", String(pressed));
      button.disabled = session.mode === "edit" || session.saving;
    }
    el.shapeControl.title =
      session.mode === "edit" ? "The shape of a safe zone cannot be changed after it is created" : "";
    const shapeGroup = el.shapeControl?.closest(".input-group");
    if (shapeGroup) shapeGroup.hidden = !POLYGON_DRAWING_ENABLED;
    el.circleFields.hidden = polygon;
    el.polygonFields.hidden = !polygon;
  }

  function renderCard() {
    if (!session) {
      el.card.hidden = true;
      return;
    }
    // The card is shown from the start so the shape can be chosen first.
    el.card.hidden = false;
    const saving = session.saving;
    el.name.disabled = saving;
    el.radius.disabled = saving;
    el.range.disabled = saving;
    el.cancelCard.disabled = saving;
    el.save.disabled = saving;
    el.save.textContent = saving ? "Saving..." : session.mode === "create" ? "Save zone" : "Save changes";
    el.card.setAttribute("aria-busy", String(saving));
    renderShape();
    renderPolygonControls();
  }

  function renderCoords() {
    el.coords.textContent = session?.center ? formatLatLng(session.center.lat, session.center.lng) : "—";
  }

  function renderRangeFill() {
    const value = Number(el.range.value);
    const pct = ((value - RADIUS_SLIDER_MIN_M) / (RADIUS_SLIDER_MAX_M - RADIUS_SLIDER_MIN_M)) * 100;
    el.range.style.setProperty("--fill", `${clamp(pct, 0, 100)}%`);
    el.rangeValue.textContent = formatDistance(session ? session.radius : value);
  }

  // Circle ------------------------------------------------------------------------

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

  function clearCircle(target = session) {
    target.marker?.remove();
    target.circle?.remove();
    target.marker = null;
    target.circle = null;
    target.center = null;
  }

  // Polygon -----------------------------------------------------------------------

  /** The ring as sent to the API: wrapped, rounded to 6 decimals, closed. */
  function payloadRing() {
    return poly.closeRing(
      session.vertices.map((latlng) => ({
        lat: round(latlng.lat, 6),
        lng: round(poly.wrapLongitude(latlng.lng), 6),
      })),
    );
  }

  /** Validation of the current points; "too few" is a hint, not an error. */
  function polygonValidation() {
    if (session.vertices.length < poly.MIN_POINTS) return { valid: false, code: "too_few", error: null };
    return poly.validatePolygon(payloadRing());
  }

  function renderPolygonControls() {
    if (!session || !isPolygon()) return;
    const count = session.vertices.length;
    el.vertexCount.textContent =
      count === 0
        ? "None yet"
        : `${count} ${count === 1 ? "point" : "points"}${count < poly.MIN_POINTS ? ` · add ${poly.MIN_POINTS - count} more` : ""}`;
    const saving = session.saving;
    el.undo.disabled = saving || count === 0;
    el.clear.disabled = saving || count === 0;
    el.closeShape.disabled = saving || session.closed || count < poly.MIN_POINTS;
  }

  const firstClosable = () => !session.closed && session.vertices.length >= poly.MIN_POINTS;

  /**
   * Redraw the outline and its validity, the first point's "click to close"
   * hint and the "+" handles. `changed` means the user just changed the
   * geometry, which clears a server error still on display.
   */
  function refreshPolygon({ rebuildHandles = false, changed = false } = {}) {
    if (!session || !isPolygon()) return;
    if (rebuildHandles) buildHandles();
    const latlngs = session.vertices;
    if (!session.outline) {
      session.outline = L.polygon([], {
        pane: "editor",
        weight: 2.5,
        fillOpacity: 0.16,
        interactive: false,
      }).addTo(map);
    }
    session.outline.setLatLngs(latlngs);
    const validation = polygonValidation();
    const invalid = !validation.valid && validation.code !== "too_few";
    const color = invalid ? INVALID_COLOR : session.color;
    session.outline.setStyle({
      color,
      fillColor: color,
      dashArray: session.closed && !invalid ? null : "8 6",
      fillOpacity: latlngs.length >= poly.MIN_POINTS ? (invalid ? 0.12 : 0.16) : 0,
    });
    el.card.toggleAttribute("data-invalid", invalid);
    session.validationError = invalid ? validation.error : null;
    if (invalid) setError(validation.error);
    else if (changed || session.showingValidationError) setError(null);
    session.showingValidationError = invalid;

    // Only swap the first handle's icon when its state flips: replacing the
    // icon of a marker that is being dragged would end the drag.
    const closable = firstClosable();
    const first = session.handles[0];
    if (first && first.closable !== closable) {
      first.closable = closable;
      first.setIcon(vertexIcon(session.color, { first: true, closable }));
    }
    buildMidpoints();
    renderPolygonControls();
    renderBanner();
  }

  function buildHandles() {
    for (const handle of session.handles) handle.remove();
    session.handles = session.vertices.map((latlng, index) => {
      const handle = L.marker(latlng, {
        draggable: true,
        autoPan: true,
        keyboard: true,
        title: index === 0 ? "First point: drag to move, click to close the shape" : `Point ${index + 1}: drag to move`,
        alt: `Zone point ${index + 1}`,
        icon: vertexIcon(session.color, { first: index === 0, closable: index === 0 && firstClosable() }),
        zIndexOffset: 1000,
      }).addTo(map);
      handle.closable = index === 0 && firstClosable();
      handle.on("click", () => {
        if (!session || session.saving) return;
        if (index === 0 && !session.closed && session.vertices.length >= poly.MIN_POINTS) closeShape();
      });
      handle.on("drag", (event) => {
        if (!session) return;
        session.vertices[index] = event.target.getLatLng();
        session.dirty = true;
        refreshPolygon({ changed: true });
      });
      handle.on("contextmenu", (event) => {
        L.DomEvent.preventDefault(event.originalEvent);
        if (!session || session.saving) return;
        removeVertex(index);
      });
      return handle;
    });
  }

  function midpointOf(index) {
    const a = session.vertices[index];
    const b = session.vertices[(index + 1) % session.vertices.length];
    return L.latLng((a.lat + b.lat) / 2, (a.lng + b.lng) / 2);
  }

  /** One "+" handle per edge of a closed shape; moved in place while dragging. */
  function buildMidpoints() {
    const count = session.vertices.length;
    const wanted = session.closed && !session.saving && count < poly.MAX_POINTS ? count : 0;
    if (wanted > 0 && session.midpoints.length === wanted) {
      session.midpoints.forEach((midpoint, index) => midpoint.setLatLng(midpointOf(index)));
      return;
    }
    for (const midpoint of session.midpoints) midpoint.remove();
    session.midpoints = [];
    for (let index = 0; index < wanted; index += 1) {
      const midpoint = L.marker(midpointOf(index), {
        keyboard: true,
        title: "Add a point here",
        alt: "Add a zone point",
        icon: midpointIcon(),
        zIndexOffset: 900,
        opacity: 0.85,
      }).addTo(map);
      midpoint.on("click", () => {
        if (!session || session.saving) return;
        session.vertices.splice(index + 1, 0, midpoint.getLatLng());
        session.dirty = true;
        refreshPolygon({ rebuildHandles: true, changed: true });
      });
      session.midpoints.push(midpoint);
    }
  }

  function addVertex(latlng) {
    if (session.vertices.length >= poly.MAX_POINTS) {
      setError(`A zone can have at most ${poly.MAX_POINTS} points.`);
      return;
    }
    const previous = session.vertices[session.vertices.length - 1];
    session.vertices.push(previous ? nearLongitude(latlng, previous.lng) : latlng.wrap());
    session.dirty = true;
    refreshPolygon({ rebuildHandles: true, changed: true });
  }

  function removeVertex(index) {
    session.vertices.splice(index, 1);
    if (session.vertices.length < poly.MIN_POINTS) session.closed = false;
    session.dirty = true;
    refreshPolygon({ rebuildHandles: true, changed: true });
  }

  function closeShape() {
    if (!session || session.saving || session.closed || session.vertices.length < poly.MIN_POINTS) return;
    session.closed = true;
    refreshPolygon();
    if (!session.validationError) el.name.focus({ preventScroll: true });
  }

  function undoVertex() {
    if (!session || session.saving || session.vertices.length === 0) return;
    session.closed = false;
    removeVertex(session.vertices.length - 1);
  }

  function clearVertices() {
    if (!session || session.saving || session.vertices.length === 0) return;
    session.vertices = [];
    session.closed = false;
    session.dirty = true;
    refreshPolygon({ rebuildHandles: true, changed: true });
  }

  function clearPolygon(target = session) {
    for (const layer of [...target.handles, ...target.midpoints]) layer.remove();
    target.outline?.remove();
    target.handles = [];
    target.midpoints = [];
    target.outline = null;
    target.vertices = [];
    target.closed = false;
    target.validationError = null;
    el.card.removeAttribute("data-invalid");
  }

  function setShape(shape) {
    if (!POLYGON_DRAWING_ENABLED && shape === "polygon") return;
    if (!session || session.mode === "edit" || session.saving || session.shape === shape) return;
    if (shape === "polygon") clearCircle();
    else clearPolygon();
    session.shape = shape;
    setError(null);
    if (shape === "polygon") refreshPolygon({ rebuildHandles: true });
    renderCoords();
    renderBanner();
    renderCard();
  }

  // Free area --------------------------------------------------------------------
  //
  // On a phone the card spans the map's width and the banner its bottom, so
  // the middle of the map is under the card. Zones are placed and shown in the
  // part between them; on wider screens that is the whole map.

  const MIN_FREE_HEIGHT = 100;

  /** Pixels of the map covered from the top (card) and the bottom (banner). */
  function coveredEdges() {
    const area = map.getContainer().getBoundingClientRect();
    const card = el.card.getBoundingClientRect();
    if (card.width < area.width * 0.7) return { top: 0, bottom: 0 };
    const top = Math.max(0, card.bottom - area.top);
    // Phones hide the banner once the center is placed: its box is then empty.
    const banner = el.banner.getBoundingClientRect();
    const bottom = banner.height === 0 ? 0 : Math.max(0, area.bottom - banner.top);
    return area.height - top - bottom < MIN_FREE_HEIGHT ? { top: 0, bottom: 0 } : { top, bottom };
  }

  function freeBounds() {
    const { top, bottom } = coveredEdges();
    const { x, y } = map.getSize();
    return L.latLngBounds(map.containerPointToLatLng([0, y - bottom]), map.containerPointToLatLng([x, top]));
  }

  function freeCenter() {
    const { top, bottom } = coveredEdges();
    if (top === 0 && bottom === 0) return map.getCenter();
    const { x, y } = map.getSize();
    return map.containerPointToLatLng([x / 2, (top + y - bottom) / 2]);
  }

  function fitInFreeArea(bounds, padding) {
    const { top, bottom } = coveredEdges();
    const pad = top > 0 ? 16 : padding;
    map.fitBounds(bounds, { paddingTopLeft: [pad, top + pad], paddingBottomRight: [pad, bottom + pad], maxZoom: 17 });
  }

  /** Move what is at the middle of the map to the middle of its free area. */
  function centerInFreeArea() {
    const { top, bottom } = coveredEdges();
    if (top !== bottom) map.panBy([0, (bottom - top) / 2], { animate: false });
  }

  // Map interaction --------------------------------------------------------------

  function onMapClick(event) {
    if (!session || session.saving) return;
    if (isPolygon()) {
      if (!session.closed) addVertex(event.latlng);
      return;
    }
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
    if (!enabled) return;
    close();
    const polygonZone = zone?.shape === "polygon" && Array.isArray(zone.vertices);
    session = {
      mode,
      deviceId,
      zoneId: zone?.id ?? null,
      original: zone,
      color,
      shape: polygonZone ? "polygon" : "circle",
      center: null,
      radius: DEFAULT_RADIUS_M,
      radiusInvalid: false,
      saving: false,
      marker: null,
      circle: null,
      vertices: [],
      handles: [],
      midpoints: [],
      outline: null,
      closed: false,
      dirty: false,
      validationError: null,
      showingValidationError: false,
    };
    map.getContainer().classList.add("map--drawing");
    map.on("click", onMapClick);

    el.title.textContent = mode === "create" ? "New safe zone" : "Edit safe zone";
    el.device.textContent = deviceName;
    el.name.value = zone?.name ?? suggestedName;
    setRadius(zone && zone.radius_m > 0 ? zone.radius_m : DEFAULT_RADIUS_M);
    setError(null);

    if (polygonZone) {
      // Handles for the distinct points; the ring is closed again on save.
      const ring = poly.unwrapLongitudes(poly.openRing(zone.vertices));
      session.vertices = ring.map(({ lat, lng }) => L.latLng(lat, lng));
      session.closed = session.vertices.length >= poly.MIN_POINTS;
      refreshPolygon({ rebuildHandles: true });
    } else if (zone && Number.isFinite(zone.center_lat) && Number.isFinite(zone.center_lng)) {
      setCenter(L.latLng(zone.center_lat, zone.center_lng));
    }
    renderCoords();
    renderBanner();
    renderCard();
    onChange?.(session);
    // Last: how much of the map is free depends on the card and the banner.
    if (session.vertices.length > 0) fitInFreeArea(L.latLngBounds(session.vertices), 80);
    else if (session.circle) fitInFreeArea(session.circle.getBounds(), 80);
    else centerInFreeArea();
  }

  function close() {
    if (!session) return;
    const closed = session;
    session = null;
    clearCircle(closed);
    clearPolygon(closed);
    map.off("click", onMapClick);
    map.getContainer().classList.remove("map--drawing");
    setError(null);
    renderBanner();
    renderCard();
    onChange?.(null, closed);
  }

  /**
   * `{ payload }` (null when an edit changes nothing) or `{ error, focus }`.
   * Checks run in the order a user fixes them: something drawn, a name, then
   * the shape itself.
   */
  function buildPayload(name) {
    const nameMissing = { error: "Give the safe zone a name.", focus: el.name };
    if (isPolygon()) {
      if (session.vertices.length < poly.MIN_POINTS) {
        return { error: `Click on the map to add at least ${poly.MIN_POINTS} points.` };
      }
      if (!name) return nameMissing;
      const validation = polygonValidation();
      if (!validation.valid) return { error: validation.error };
      const vertices = payloadRing();
      if (session.mode === "create") return { payload: { name, shape: "polygon", vertices } };
      const payload = {};
      if (name !== session.original.name) payload.name = name;
      if (session.dirty) payload.vertices = vertices;
      return { payload: Object.keys(payload).length > 0 ? payload : null };
    }

    if (!session.center) return { error: "Click on the map to place the zone center first." };
    if (!name) return nameMissing;
    if (session.radiusInvalid || !(session.radius > 0 && session.radius <= MAX_RADIUS_M)) {
      return {
        error: `Radius must be greater than 0 and at most ${MAX_RADIUS_M.toLocaleString("en-US")} m.`,
        focus: el.radius,
      };
    }
    const center = session.center.wrap();
    const full = {
      name,
      center_lat: round(center.lat, 6),
      center_lng: round(center.lng, 6),
      radius_m: round(session.radius, 1),
    };
    if (session.mode === "create") return { payload: full };
    const original = session.original;
    const payload = {};
    if (name !== original.name) payload.name = name;
    if (
      Math.abs(full.center_lat - original.center_lat) > 1e-7 ||
      Math.abs(full.center_lng - original.center_lng) > 1e-7
    ) {
      payload.center_lat = full.center_lat;
      payload.center_lng = full.center_lng;
    }
    if (Math.abs(full.radius_m - original.radius_m) >= 0.05) payload.radius_m = full.radius_m;
    return { payload: Object.keys(payload).length > 0 ? payload : null };
  }

  async function save(event) {
    event.preventDefault();
    if (!session || session.saving) return;
    const name = el.name.value.trim();
    if (isPolygon() && session.vertices.length >= poly.MIN_POINTS && !session.closed) {
      // Saving closes the ring.
      session.closed = true;
      refreshPolygon();
    }
    const built = buildPayload(name);
    if (built.error) {
      setError(built.error);
      built.focus?.focus();
      return;
    }
    if (built.payload === null) {
      close();
      return;
    }

    const current = session;
    current.saving = true;
    setError(null);
    renderCard();
    if (isPolygon()) buildMidpoints();
    try {
      await onSave({ mode: current.mode, deviceId: current.deviceId, zoneId: current.zoneId, payload: built.payload });
      if (session === current) close();
    } catch (error) {
      if (session !== current) return;
      current.saving = false;
      setError(error?.message || "Could not save the safe zone.");
      renderCard();
      if (isPolygon()) buildMidpoints();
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
    if (!freeBounds().contains(bounds)) fitInFreeArea(bounds, 60);
  };
  el.radius.addEventListener("change", revealCircle);
  el.range.addEventListener("change", revealCircle);

  for (const button of el.shapeButtons) {
    button.addEventListener("click", () => setShape(button.dataset.shape));
  }
  el.undo.addEventListener("click", undoVertex);
  el.clear.addEventListener("click", clearVertices);
  el.closeShape.addEventListener("click", closeShape);

  el.form.addEventListener("submit", save);
  el.cancelCard.addEventListener("click", close);
  el.cancel.addEventListener("click", close);
  el.useCenter.addEventListener("click", () => {
    if (!session || session.saving) return;
    if (isPolygon()) {
      if (!session.closed) addVertex(freeCenter());
      return;
    }
    setCenter(freeCenter().wrap());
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
    /** "circle" or "polygon" while editing, else null. */
    get shape() {
      return session?.shape ?? null;
    },
    /** True while the given zone is open in the editor. */
    isEditing: (deviceId, zoneId) => session !== null && session.deviceId === deviceId && session.zoneId === zoneId,
  };
}
