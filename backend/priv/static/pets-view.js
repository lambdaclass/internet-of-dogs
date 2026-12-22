// The three places that show a pet at a glance: the My Pets grid, the card
// that slides over the map, and the top of the pet detail sheet.
//
// All of them render the same plain model (`petModel` in app.js, computed by
// pet-status.js) and report clicks through `actions`, called with the pet id.
// Nothing here talks to the API.
//
// Security: pet and zone names are rendered with `textContent` (the `h`
// helper) only.

import { h, icon } from "./dom.js";
import { RING_QUEUED_TEXT } from "./pet-status.js";

/** Whole seconds until `readyAt` (epoch ms), rounded up; 0 once reached. */
const secondsUntil = (readyAt) => Math.max(0, Math.ceil((readyAt - Date.now()) / 1000));

function setText(node, text) {
  if (node.textContent !== text) node.textContent = text;
}

/** Run a card action without also opening the pet's detail sheet. */
const contained = (action) => (event) => {
  event.stopPropagation();
  action();
};

// Shared pieces ----------------------------------------------------------------------

/** A battery outline filled to `pct`; decorative, the label carries the value. */
function createBatteryMeter() {
  const fill = h("span", { className: "battery-meter__fill" });
  const root = h("span", { className: "battery-meter", "aria-hidden": "true" }, fill);
  return {
    root,
    update({ pct, level }) {
      root.dataset.level = level ?? "unknown";
      fill.style.width = `${pct ?? (level === null ? 0 : { normal: 100, low: 20, critical: 8 }[level])}%`;
    },
  };
}

/** The status chips of a card: battery, connection, proximity, safe zone and power mode. */
function createChips() {
  const meter = createBatteryMeter();
  const batteryText = h("span");
  const connectionText = h("span");
  const proximityText = h("span");
  const zoneIcon = h("span", { className: "chip__icon" });
  const zoneText = h("span", { className: "chip__text" });
  const powerIcon = h("span", { className: "chip__icon" });
  const powerText = h("span");
  const chip = (kind, ...children) => h("li", { className: "chip", "data-chip": kind }, ...children);
  const chips = {
    battery: chip("battery", meter.root, batteryText),
    connection: chip("connection", h("span", { className: "status-dot", "aria-hidden": "true" }), connectionText),
    proximity: chip("proximity", icon("locate", { size: 14 }), proximityText),
    zone: chip("zone", zoneIcon, zoneText),
    power: chip("power", powerIcon, powerText),
  };
  const root = h("ul", { className: "chips", "aria-label": "Status" }, ...Object.values(chips));

  function setIcon(host, name) {
    if (host.dataset.name === name) return;
    host.dataset.name = name;
    host.replaceChildren(icon(name, { size: 14 }));
  }

  return {
    root,
    update(pet) {
      meter.update(pet.battery);
      setText(batteryText, pet.battery.label);
      chips.battery.dataset.tone = pet.battery.level ?? "unknown";
      chips.battery.title = pet.battery.level === null ? "Battery not reported yet" : `Battery: ${pet.battery.level}`;

      setText(connectionText, pet.connection.label);
      chips.connection.dataset.tone = pet.connection.key;
      chips.connection.title = pet.seenTitle;

      chips.proximity.hidden = !pet.proximity;
      if (pet.proximity) {
        setText(proximityText, pet.proximity.label);
        chips.proximity.dataset.tone = pet.proximity.key;
        chips.proximity.title = "From this device's location to the latest fix";
      }

      chips.zone.hidden = !pet.zone;
      if (pet.zone) {
        setText(zoneText, pet.zone.label);
        setIcon(zoneIcon, pet.zone.key === "inside" ? "shieldCheck" : "shieldX");
        chips.zone.dataset.tone = pet.zone.key;
        chips.zone.title = pet.zone.label;
      }

      chips.power.hidden = !pet.power;
      if (pet.power) {
        setText(powerText, pet.power.label);
        setIcon(powerIcon, pet.power.key === "lost" || pet.power.key === "live" ? "radio" : "leaf");
        chips.power.dataset.tone = pet.power.key;
      }
    },
  };
}

function updateAvatar(node, pet) {
  if (!node.firstChild) node.append(icon("paw", { size: node.dataset.size === "lg" ? 24 : 20 }));
  node.style.background = pet.color;
  node.classList.toggle("is-lost", pet.lost === "active");
}

function updateFavorite(button, pet) {
  const label = pet.favorite ? `Remove ${pet.name} from favorites` : `Favorite ${pet.name}`;
  button.setAttribute("aria-pressed", String(pet.favorite));
  button.setAttribute("aria-label", label);
  button.title = label;
  const name = pet.favorite ? "starFilled" : "star";
  if (button.dataset.star === name) return;
  button.dataset.star = name;
  button.replaceChildren(icon(name, { size: 22 }));
}

/**
 * The Ring button: idle, sending, or counting down the server's cooldown.
 * It says "Queued", never "Ringing": the server only records the request.
 */
function updateRing(button, label, pet, idleLabel) {
  const left = secondsUntil(pet.ring.readyAt);
  const queued = left > 0;
  button.dataset.ring = pet.ring.sending ? "sending" : queued ? "queued" : "idle";
  // Not `disabled`, which would drop keyboard focus; app.js ignores the click.
  button.setAttribute("aria-disabled", String(pet.ring.sending || queued));
  button.setAttribute(
    "aria-label",
    queued ? `Ring request for ${pet.name} queued` : `Request a ring on ${pet.name}'s collar`,
  );
  button.title = queued ? RING_QUEUED_TEXT : "Ask the collar to ring";
  setText(label, pet.ring.sending ? "Sending..." : queued ? `Queued (${left}s)` : idleLabel);
}

/** Put `nodes` into `list` in order, touching the DOM only when they differ. */
function placeInOrder(list, nodes) {
  const current = [...list.children];
  if (nodes.length === current.length && nodes.every((node, index) => node === current[index])) return;
  list.replaceChildren(...nodes);
}

// My Pets ----------------------------------------------------------------------------

function createCard(petId, actions) {
  const act = (name) => contained(() => actions[name](petId));
  const chips = createChips();
  const refs = {
    avatar: h("span", { className: "pet-avatar", "aria-hidden": "true" }),
    open: h("button", { type: "button", className: "pet-card__open", onclick: act("open") }),
    seen: h("span", { className: "pet-card__seen" }),
    favorite: h("button", { type: "button", className: "favorite-btn", onclick: act("toggleFavorite") }),
    lostTime: h("span", { className: "lost-strip__time" }),
    found: h("button", { type: "button", className: "btn btn--sm lost-strip__found", onclick: act("markFound") }),
    ringLabel: h("span"),
  };
  refs.lost = h(
    "div",
    { className: "lost-strip", hidden: true },
    h("span", { className: "lost-strip__pulse", "aria-hidden": "true" }),
    h("div", { className: "lost-strip__text" }, h("strong", {}, "LOST · Live Tracking"), refs.lostTime),
    h(
      "div",
      { className: "lost-strip__actions" },
      h("button", { type: "button", className: "btn btn--sm lost-strip__map", onclick: act("showOnMap") }, "View on map"),
      refs.found,
    ),
  );
  refs.ring = h(
    "button",
    { type: "button", className: "card-action card-action--ring", onclick: act("ring") },
    icon("volume", { size: 18 }),
    refs.ringLabel,
  );
  refs.map = h(
    "button",
    { type: "button", className: "card-action", onclick: act("showOnMap") },
    icon("pin", { size: 18 }),
    "View on map",
  );
  refs.details = h(
    "button",
    { type: "button", className: "card-action card-action--details", onclick: act("open") },
    "Details",
    icon("chevronRight", { size: 16 }),
  );
  const root = h(
    "li",
    // The whole card opens the sheet for pointers; the name and Details
    // buttons do the same for keyboards and assistive technology.
    { className: "pet-card", "data-pet-id": petId, onclick: () => actions.open(petId) },
    h(
      "div",
      { className: "pet-card__header" },
      refs.avatar,
      h("div", { className: "pet-card__titles" }, h("h3", { className: "pet-card__name" }, refs.open), refs.seen),
      refs.favorite,
    ),
    refs.lost,
    chips.root,
    h("div", { className: "pet-card__actions" }, refs.ring, refs.map, refs.details),
  );

  function update(pet) {
    root.classList.toggle("pet-card--lost", pet.lost === "active");
    updateAvatar(refs.avatar, pet);
    setText(refs.open, pet.name);
    refs.open.title = pet.name;
    setText(refs.seen, pet.seen);
    refs.seen.title = pet.seenTitle;
    updateFavorite(refs.favorite, pet);
    refs.lost.hidden = pet.lost !== "active";
    setText(refs.lostTime, pet.lostLeft ?? "");
    refs.found.disabled = pet.lostPending;
    setText(refs.found, pet.lostPending ? "Saving..." : "Mark as Found");
    chips.update(pet);
    updateRing(refs.ring, refs.ringLabel, pet, "Ring");
    refs.map.setAttribute("aria-label", `View ${pet.name} on the map`);
    refs.details.setAttribute("aria-label", `Details for ${pet.name}`);
  }

  return { root, update };
}

/**
 * The grid of pet cards, with favorites pinned in a section of their own.
 *
 * @param {object} options
 * @param {object} options.elements `favorites` and `others` (sections),
 *   `favoritesGrid` and `othersGrid` (lists), `othersTitle` and `count`.
 * @param {object} options.actions `open`, `toggleFavorite`, `ring`,
 *   `showOnMap` and `markFound`, each called with a pet id.
 */
export function createPetsView({ elements: el, actions }) {
  /** pet id -> card */
  const cards = new Map();

  /** Show exactly these pets, in this order within each section. */
  function render(pets) {
    const focused = document.activeElement;
    const ids = new Set(pets.map((pet) => pet.id));
    for (const [id, card] of cards) {
      if (ids.has(id)) continue;
      card.root.remove();
      cards.delete(id);
    }
    const placed = { favorites: [], others: [] };
    for (const pet of pets) {
      if (!cards.has(pet.id)) cards.set(pet.id, createCard(pet.id, actions));
      const card = cards.get(pet.id);
      card.update(pet);
      placed[pet.favorite ? "favorites" : "others"].push(card.root);
    }
    placeInOrder(el.favoritesGrid, placed.favorites);
    placeInOrder(el.othersGrid, placed.others);
    el.favorites.hidden = placed.favorites.length === 0;
    el.others.hidden = placed.others.length === 0;
    // Without favorites there is a single grid, which needs no heading.
    el.othersTitle.hidden = placed.favorites.length === 0;
    setText(el.count, pets.length > 0 ? String(pets.length) : "");
    // A card that moved between sections loses keyboard focus: give it back.
    if (focused instanceof HTMLElement && focused !== document.activeElement && focused.isConnected) {
      focused.focus({ preventScroll: true });
    }
  }

  return {
    render,
    /** Refresh one pet in place (its favorite flag must not have changed). */
    update: (pet) => cards.get(pet.id)?.update(pet),
    /** Bring a card into view and point at it briefly. */
    reveal(id) {
      const root = cards.get(id)?.root;
      if (!root) return;
      root.scrollIntoView({ block: "nearest" });
      root.classList.add("pet-card--new");
      setTimeout(() => root.classList.remove("pet-card--new"), 2500);
    },
  };
}

// Map card ---------------------------------------------------------------------------

/**
 * The compact card over the map for the selected pet.
 *
 * @param {object} options
 * @param {object} options.elements The card's static nodes.
 * @param {object} options.actions `toggleFavorite`, `ring`, `open`,
 *   `reportLost` and `markFound`, each called with the shown pet's id.
 */
export function createMapCard({ elements: el, actions }) {
  let petId = null;
  const chips = createChips();
  el.chips.replaceChildren(chips.root);
  const act = (name) => () => {
    if (petId !== null) actions[name](petId);
  };
  el.favorite.addEventListener("click", act("toggleFavorite"));
  el.ring.addEventListener("click", act("ring"));
  el.details.addEventListener("click", act("open"));
  el.report.addEventListener("click", act("reportLost"));
  el.found.addEventListener("click", act("markFound"));

  /** Show `pet`, or hide the card with null. */
  function render(pet) {
    petId = pet?.id ?? null;
    el.root.hidden = !pet;
    if (!pet) return;
    el.root.classList.toggle("map-pet--lost", pet.lost === "active");
    updateAvatar(el.avatar, pet);
    setText(el.name, pet.name);
    setText(el.seen, pet.lost === "active" ? `LOST · ${pet.lostLeft ?? "Live Tracking"} · ${pet.seen}` : pet.seen);
    updateFavorite(el.favorite, pet);
    chips.update(pet);
    updateRing(el.ring, el.ringLabel, pet, "Ring");
    el.report.hidden = pet.lost === "active";
    el.report.disabled = pet.lostPending;
    el.found.hidden = pet.lost !== "active";
    el.found.disabled = pet.lostPending;
  }

  return { render };
}

// Detail sheet: header, status and quick actions -------------------------------------

/**
 * The top of the pet detail sheet.
 *
 * @param {object} options
 * @param {object} options.elements The sheet's static nodes.
 * @param {object} options.actions `toggleFavorite`, `ring`, `showOnMap` and
 *   `showHistory` (called with the pet id), and `enableNearby`.
 */
export function createSheetSummary({ elements: el, actions }) {
  let petId = null;
  const meter = createBatteryMeter();
  el.batteryMeter.replaceChildren(meter.root);
  const act = (name) => () => {
    if (petId !== null) actions[name](petId);
  };
  el.favorite.addEventListener("click", act("toggleFavorite"));
  el.ring.addEventListener("click", act("ring"));
  el.map.addEventListener("click", act("showOnMap"));
  el.history.addEventListener("click", act("showHistory"));
  el.enableNearby.addEventListener("click", () => actions.enableNearby());

  /** `nearbyStatus` is the state of nearby.js: it decides what the proximity tile offers. */
  function render(pet, nearbyStatus) {
    petId = pet.id;
    updateAvatar(el.avatar, pet);
    setText(el.name, pet.name);
    setText(el.seen, pet.seen);
    el.seen.title = pet.seenTitle;
    updateFavorite(el.favorite, pet);

    meter.update(pet.battery);
    setText(el.battery, pet.battery.label);
    el.batteryTile.dataset.tone = pet.battery.level ?? "unknown";
    setText(el.connection, pet.connection.label);
    setText(el.connectionAgo, pet.seenAgo ?? "No fix yet");
    el.connectionTile.dataset.tone = pet.connection.key;

    // Distance first when it is known, else the safe zone; the other goes below.
    const main = pet.proximity ?? pet.zone;
    const second = pet.proximity ? pet.zone : null;
    setText(el.proximity, main?.label ?? "Unknown");
    setText(el.proximityDetail, second?.label ?? "");
    el.proximityDetail.hidden = !second;
    el.proximityTile.dataset.tone = main?.key ?? "unknown";
    el.enableNearby.hidden = nearbyStatus === "active" || nearbyStatus === "unsupported";
    el.enableNearby.disabled = nearbyStatus === "requesting";
    setText(el.enableNearby, nearbyStatus === "requesting" ? "Locating..." : "Enable Nearby");

    updateRing(el.ring, el.ringLabel, pet, "Ring collar");
    // `ringStatus` is a live region, so it only changes with the request
    // itself: the countdown is in the button and the age in a plain line.
    const queued = secondsUntil(pet.ring.readyAt) > 0;
    setText(el.ringStatus, queued ? RING_QUEUED_TEXT : "");
    setText(el.ringLast, pet.ring.requestedAgo ? `Last ring requested ${pet.ring.requestedAgo}` : "");
    el.ringLast.hidden = queued || !pet.ring.requestedAgo;
  }

  return { render };
}
