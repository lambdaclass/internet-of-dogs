// Community pet map layer: other owners' pets, read-only.
//
// The server only ever sends sanitized `CommunityPet` objects (name, the
// owner's optional community handle, status, position, approximation flags
// and time), and this module never asks for or shows anything else: no edit
// controls, no private fields. Owners without a handle are shown by pet name
// only.
//
// Map layers (panes are created by app.js):
// - `community-halos` (z 340, below safe zones): the dashed ~150 m area of an
//   approximate position, so it never looks like an owner's safe zone.
// - `community-pins` (z 440, below own fixes): a teal paw pin.
// - `community-lost` (z 455, above own fixes): a pulsing red pin for pets their
//   owners reported lost, which the server reports at their exact position.
//
// Security: every API string reaches the DOM through `textContent` (the `h`
// helper), and Leaflet only ever receives DOM nodes, never HTML strings.

import { h, icon } from "./dom.js";
import * as fmt from "./format.js";

const DEFAULT_RADIUS_M = 150;
const FOCUS_ZOOM = 16;
const HALO_STYLE = {
  pane: "community-halos",
  color: "#0f766e",
  weight: 1.5,
  opacity: 0.75,
  dashArray: "4 6",
  fillColor: "#14b8a6",
  fillOpacity: 0.09,
  interactive: false,
};

const isFiniteNumber = fmt.isFiniteNumber;

function validPet(pet) {
  return (
    pet &&
    typeof pet.pet_id === "string" &&
    typeof pet.name === "string" &&
    isFiniteNumber(pet.latitude) &&
    isFiniteNumber(pet.longitude)
  );
}

/**
 * The owner's optional public handle, or null when they chose to show only
 * the pet's name (the server sends `owner_handle: null`).
 */
export function ownerHandle(pet) {
  const handle = typeof pet?.owner_handle === "string" ? pet.owner_handle.trim() : "";
  return handle || null;
}

/** "lost" | "approx" | "exact" */
function kindOf(pet) {
  if (pet.is_lost === true) return "lost";
  return pet.is_approximate === true ? "approx" : "exact";
}

function radiusOf(pet) {
  return isFiniteNumber(pet.approximate_radius_m) && pet.approximate_radius_m > 0
    ? pet.approximate_radius_m
    : DEFAULT_RADIUS_M;
}

function statusOf(pet) {
  switch (kindOf(pet)) {
    case "lost":
      return { short: "Lost", long: "LOST PET · Exact location" };
    case "approx":
      return { short: `~${radiusOf(pet)} m`, long: `Community · ~${radiusOf(pet)} m area` };
    default:
      return { short: "Exact", long: "Community · Exact location" };
  }
}

function pinIcon(pet) {
  const kind = kindOf(pet);
  const size = kind === "lost" ? 34 : 26;
  // DivIcon content is a DOM node, never an HTML string.
  const node = h(
    "div",
    { className: `community-pin community-pin--${kind}` },
    kind === "lost" ? h("span", { className: "community-pin__pulse" }) : null,
    h("span", { className: "community-pin__body" }, icon("paw", { size: kind === "lost" ? 17 : 14 })),
  );
  return L.divIcon({
    className: "community-pin-icon",
    html: node,
    iconSize: [size, size],
    iconAnchor: [size / 2, size / 2],
    popupAnchor: [0, -size / 2],
    tooltipAnchor: [0, -size / 2],
  });
}

const byPriority = (a, b) =>
  Number(b.pet.is_lost === true) - Number(a.pet.is_lost === true) ||
  (fmt.timeOf(b.pet.recorded_at) || 0) - (fmt.timeOf(a.pet.recorded_at) || 0) ||
  a.pet.name.localeCompare(b.pet.name);

/**
 * @param {object} options
 * @param {L.Map} options.map
 * @param {L.LayerGroup} options.layer Group that holds every community layer.
 * @param {object} options.elements Toolbar chips, counts and the list on My Pets.
 * @param {() => void} options.onBeforeFocus Called before the map moves to a pet
 *   (app.js opens the live map and turns Follow off).
 * @param {(counts: {total: number, lost: number}) => void} [options.onChange]
 *   Called after the set of pets or the filters change, also once while this
 *   function runs.
 */
export function createCommunity({ map, layer, elements: el, onBeforeFocus, onChange }) {
  const s = {
    /** pet id -> { pet, kind, pin, halo, row, popupTime } */
    entries: new Map(),
    enabled: true,
    lostOnly: false,
    /** False while the history explorer replaces the live map. */
    suspended: false,
    loaded: false,
  };

  const passesFilter = (pet) => !s.lostOnly || pet.is_lost === true;

  // Map layers -------------------------------------------------------------------

  function syncLayerOnMap() {
    const show = s.enabled && !s.suspended;
    if (show && !map.hasLayer(layer)) layer.addTo(map);
    else if (!show && map.hasLayer(layer)) layer.remove();
  }

  function tooltip(entry) {
    const { pet } = entry;
    const handle = ownerHandle(pet);
    const status = statusOf(pet).short;
    return h(
      "div",
      { className: "community-tooltip" },
      h("strong", {}, pet.name),
      h("span", {}, handle ? `${handle} · ${status}` : status),
    );
  }

  function popup(entry) {
    const { pet } = entry;
    const status = statusOf(pet);
    const handle = ownerHandle(pet);
    const time = h("span", { className: "community-popup__time", title: fmt.formatTime(pet.recorded_at) });
    entry.popupTime = time;
    renderPopupTime(entry);
    return h(
      "div",
      { className: "popup community-popup" },
      h("div", { className: "popup__title" }, icon("paw", { size: 15, className: "community-popup__paw" }), pet.name),
      handle ? h("div", { className: "community-popup__owner" }, `Owned by ${handle}`) : null,
      h("span", { className: `community-badge community-badge--${kindOf(pet)}` }, status.long),
      h(
        "div",
        { className: "community-popup__footer" },
        time,
        h(
          "button",
          {
            type: "button",
            className: "btn btn--soft btn--sm",
            onclick: () => center(pet.pet_id),
          },
          icon("focus", { size: 14 }),
          "Center",
        ),
      ),
    );
  }

  function renderPopupTime(entry) {
    if (!entry.popupTime) return;
    entry.popupTime.textContent = `Updated ${fmt.formatAgo(entry.pet.recorded_at)}`;
  }

  function createPin(entry) {
    const { pet } = entry;
    const pin = L.marker([pet.latitude, pet.longitude], {
      icon: pinIcon(pet),
      pane: entry.kind === "lost" ? "community-lost" : "community-pins",
      title: `${pet.name} (${entry.kind === "lost" ? "lost pet" : "community pet"})`,
      riseOnHover: true,
    });
    pin.bindPopup(() => popup(entry), { className: "community-popup-wrap", minWidth: 200 });
    pin.bindTooltip(() => tooltip(entry), { direction: "top" });
    pin.on("popupclose", () => {
      entry.popupTime = null;
    });
    return pin;
  }

  /** Create, move or restyle the pin and halo of an entry. */
  function syncLayers(entry) {
    const { pet } = entry;
    const kind = kindOf(pet);
    const latlng = [pet.latitude, pet.longitude];
    const visible = passesFilter(pet);

    // A pin cannot change pane, so a lost/found transition recreates it.
    const wasOpen = entry.pin?.isPopupOpen() ?? false;
    if (entry.pin && entry.kind !== kind) {
      layer.removeLayer(entry.pin);
      entry.pin = null;
    }
    entry.kind = kind;
    if (!entry.pin) {
      entry.pin = createPin(entry);
    } else {
      entry.pin.setLatLng(latlng);
    }

    const wantsHalo = kind === "approx";
    if (wantsHalo && !entry.halo) {
      entry.halo = L.circle(latlng, { ...HALO_STYLE, radius: radiusOf(pet), className: "community-halo" });
    } else if (wantsHalo) {
      entry.halo.setLatLng(latlng).setRadius(radiusOf(pet));
    } else if (entry.halo) {
      layer.removeLayer(entry.halo);
      entry.halo = null;
    }

    for (const each of [entry.halo, entry.pin]) {
      if (!each) continue;
      if (visible && !layer.hasLayer(each)) layer.addLayer(each);
      else if (!visible && layer.hasLayer(each)) layer.removeLayer(each);
    }
    if (entry.pin.isPopupOpen()) entry.pin.getPopup().update();
    else if (wasOpen && visible && map.hasLayer(layer)) entry.pin.openPopup();
    if (entry.pin.isTooltipOpen()) entry.pin.getTooltip().update();
  }

  function dropLayers(entry) {
    for (const each of [entry.pin, entry.halo]) if (each) layer.removeLayer(each);
    entry.pin = null;
    entry.halo = null;
    entry.row?.root.remove();
  }

  // List and toolbar -------------------------------------------------------------

  function createRow(petId) {
    const refs = {
      dot: h("span", { className: "community-card__dot", "aria-hidden": "true" }),
      name: h("span", { className: "community-card__name" }),
      badge: h("span", { className: "community-badge" }),
      owner: h("span", { className: "community-card__owner" }),
      time: h("span", { className: "community-card__time" }),
    };
    const button = h(
      "button",
      { type: "button", className: "community-card__main", onclick: () => focus(petId) },
      refs.dot,
      h(
        "span",
        { className: "community-card__body" },
        h("span", { className: "community-card__title" }, refs.name, refs.badge),
        refs.owner,
      ),
      refs.time,
    );
    return { root: h("li", { className: "community-card" }, button), refs, button };
  }

  function updateRow(entry) {
    const { pet } = entry;
    entry.row ??= createRow(pet.pet_id);
    const { root, refs, button } = entry.row;
    const kind = kindOf(pet);
    const status = statusOf(pet);
    const handle = ownerHandle(pet);
    root.className = `community-card community-card--${kind}`;
    refs.name.textContent = pet.name;
    refs.badge.className = `community-badge community-badge--${kind}`;
    refs.badge.textContent = status.short;
    refs.owner.textContent = handle ?? "";
    refs.owner.hidden = !handle;
    refs.time.textContent = fmt.formatAgo(pet.recorded_at);
    refs.time.title = fmt.formatTime(pet.recorded_at);
    const owner = handle ? `, owned by ${handle}` : "";
    button.setAttribute(
      "aria-label",
      `${pet.name}${owner}, ${status.long}, updated ${fmt.formatAgo(pet.recorded_at)}. Show on the map`,
    );
  }

  function render() {
    const all = [...s.entries.values()];
    const lost = all.filter((entry) => entry.pet.is_lost === true).length;
    const visible = all.filter((entry) => passesFilter(entry.pet)).sort(byPriority);

    for (const entry of visible) updateRow(entry);
    for (const entry of all) if (!passesFilter(entry.pet)) entry.row?.root.remove();
    const ordered = visible.map((entry) => entry.row.root);
    const current = [...el.list.children];
    // Only reorder when needed, so keyboard focus survives live updates.
    if (ordered.length !== current.length || ordered.some((node, index) => node !== current[index])) {
      el.list.replaceChildren(...ordered);
    }

    el.panelCount.textContent = visible.length > 0 ? String(visible.length) : "";
    el.panelLost.textContent = lost > 0 ? `${lost} lost` : "";
    el.panelLost.hidden = lost === 0;
    el.empty.hidden = visible.length > 0 || !s.loaded;
    el.empty.textContent = s.lostOnly
      ? "No lost pets right now. Pets that other owners have reported as lost show up here with their exact location."
      : "No community pets yet. Pets shared by other owners appear here and on the map.";

    el.toggleCount.textContent = String(all.length);
    el.lostCount.textContent = String(lost);
    el.lostCount.hidden = lost === 0;
    el.toggle.setAttribute("aria-pressed", String(s.enabled));
    el.toggle.title = s.enabled
      ? `Hide the ${all.length} community pet(s) on the map`
      : `Show the ${all.length} community pet(s) on the map`;
    el.lostFilter.setAttribute("aria-pressed", String(s.lostOnly));
    el.lostFilter.classList.toggle("has-lost", lost > 0);
    el.lostFilter.title = s.lostOnly
      ? "Show every community pet"
      : `Show only lost pets (${lost} lost right now)`;
    onChange?.({ total: all.length, lost });
  }

  // Public operations -------------------------------------------------------------

  /** Insert or update a pet. Returns { previous, pet } or null when invalid. */
  function upsert(pet, { silent = false } = {}) {
    if (!validPet(pet)) return null;
    const entry = s.entries.get(pet.pet_id);
    const previous = entry?.pet ?? null;
    // A late, out-of-order update must not move a pet back in time.
    if (previous && fmt.timeOf(pet.recorded_at) < fmt.timeOf(previous.recorded_at)) return null;
    if (entry) {
      entry.pet = pet;
      syncLayers(entry);
    } else {
      const created = { pet, kind: kindOf(pet), pin: null, halo: null, row: null, popupTime: null };
      s.entries.set(pet.pet_id, created);
      syncLayers(created);
    }
    if (!silent) render();
    return { previous, pet };
  }

  function remove(petId) {
    const entry = s.entries.get(petId);
    if (!entry) return false;
    dropLayers(entry);
    s.entries.delete(petId);
    render();
    return true;
  }

  /** Replace every pet with a REST snapshot. */
  function replaceAll(pets) {
    const keep = new Set();
    for (const pet of Array.isArray(pets) ? pets : []) {
      if (upsert(pet, { silent: true }) !== null || s.entries.has(pet?.pet_id)) keep.add(pet.pet_id);
    }
    for (const [petId, entry] of s.entries) {
      if (!keep.has(petId)) {
        dropLayers(entry);
        s.entries.delete(petId);
      }
    }
    s.loaded = true;
    render();
  }

  /** Forget everything (sign-out or user switch). */
  function clear() {
    for (const entry of s.entries.values()) dropLayers(entry);
    s.entries.clear();
    layer.clearLayers();
    el.list.replaceChildren();
    s.loaded = false;
    render();
  }

  function setEnabled(enabled) {
    s.enabled = enabled;
    if (!enabled) map.closePopup();
    syncLayerOnMap();
    render();
  }

  function setLostOnly(lostOnly) {
    s.lostOnly = lostOnly;
    if (lostOnly && !s.enabled) s.enabled = true;
    for (const entry of s.entries.values()) syncLayers(entry);
    syncLayerOnMap();
    render();
  }

  /** Hide the layer while the history explorer is open. */
  function setSuspended(suspended) {
    s.suspended = suspended;
    syncLayerOnMap();
  }

  /** Pan and zoom to a pet without touching its popup. */
  function center(petId) {
    const entry = s.entries.get(petId);
    if (!entry) return;
    onBeforeFocus?.();
    const { pet } = entry;
    if (entry.kind === "approx") {
      const area = L.latLng(pet.latitude, pet.longitude).toBounds(radiusOf(pet) * 3);
      map.fitBounds(area, { maxZoom: 17, animate: true });
    } else {
      map.setView([pet.latitude, pet.longitude], Math.max(map.getZoom(), FOCUS_ZOOM), { animate: true });
    }
  }

  /** Show a pet on the map and open its read-only popup. */
  function focus(petId) {
    const entry = s.entries.get(petId);
    if (!entry) return;
    onBeforeFocus?.();
    if (s.lostOnly && entry.pet.is_lost !== true) setLostOnly(false);
    if (!s.enabled) setEnabled(true);
    syncLayerOnMap();
    let opened = false;
    const open = () => {
      if (opened) return;
      opened = true;
      const current = s.entries.get(petId);
      if (current?.pin && map.hasLayer(current.pin)) current.pin.openPopup();
    };
    map.once("moveend", open);
    setTimeout(open, 900);
    center(petId);
  }

  /** Refresh relative times ("Updated 14 s ago"). */
  function refreshTimes() {
    for (const entry of s.entries.values()) {
      if (entry.row?.root.isConnected) {
        entry.row.refs.time.textContent = fmt.formatAgo(entry.pet.recorded_at);
      }
      renderPopupTime(entry);
    }
  }

  el.toggle.addEventListener("click", () => setEnabled(!s.enabled));
  el.lostFilter.addEventListener("click", () => setLostOnly(!s.lostOnly));

  syncLayerOnMap();
  render();

  return {
    upsert,
    remove,
    replaceAll,
    clear,
    focus,
    setEnabled,
    setLostOnly,
    setSuspended,
    refreshTimes,
    get size() {
      return s.entries.size;
    },
    /** Positions of the pets that pass the current filter. */
    latLngs: () =>
      [...s.entries.values()]
        .filter((entry) => passesFilter(entry.pet))
        .map((entry) => L.latLng(entry.pet.latitude, entry.pet.longitude)),
    /** How many pets, filtered out or not, are within `meters` of a position. */
    countWithin: (latitude, longitude, meters) =>
      [...s.entries.values()].filter(
        ({ pet }) => fmt.distanceMeters(latitude, longitude, pet.latitude, pet.longitude) <= meters,
      ).length,
    get: (petId) => s.entries.get(petId)?.pet ?? null,
  };
}
