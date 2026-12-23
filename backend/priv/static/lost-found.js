// Community Lost & Found: the public map and feed of lost and found dogs,
// with their comments, sightings and links.
//
// This is the only view a visitor without an account sees, and it has a map
// of its own: nothing from the signed-in owner's live map (own pets, zones,
// other owners' shared pets) is ever drawn here. It shows what
// `GET /api/v1/community/reports` answers to anyone: reports, and pets their
// owners reported lost with a collar.
//
// While the view is visible, `/api/v1/community/ws` keeps the reports up to
// date. Collar positions have no public events, so the feed is also reloaded
// every minute.
//
// Security: reports are written by anyone. Every string from the API reaches
// the DOM through the `h` helper or `textContent`, Leaflet only gets DOM
// nodes, and photo addresses are built from checked ids, never taken from
// the response.

import { copyText, h, icon } from "./dom.js";
import * as fmt from "./format.js";
import {
  createManageDialog,
  createReportForm,
  currentPosition,
  describeWriteError,
  forgetToken,
  managementToken,
  rememberToken,
  reportLink,
} from "./report-form.js";

const REFRESH_MS = 60_000;
const PING_MS = 25_000;
const RECONNECT_MIN_MS = 1_000;
const RECONNECT_MAX_MS = 30_000;
const FOCUS_ZOOM = 15;
const FEED_LIMIT = 500;
const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;

const SIZES = { small: "Small", medium: "Medium", large: "Large", unknown: "Size unknown" };
const COLLARS = { yes: "Wearing a collar", no: "No collar", unknown: "Not sure about a collar" };
const CUSTODY = { with_finder: "Safe with the person who found it", roaming: "Still loose in the area" };
const KIND_LABEL = { lost: "Lost", found: "Found", collar: "Lost · Live collar" };
const PIN_ICON = { lost: "siren", found: "paw", collar: "radio", sighting: "eye", draft: "pin" };
const EMAIL = /^[\w.+-]+@[\w-]+(\.[\w-]+)+$/;
const PHONE = /^\+?[\d\s().-]{6,24}$/;

const label = (table, key) => (Object.hasOwn(table, key) ? table[key] : null);
const hasPosition = (item) => fmt.isFiniteNumber(item?.latitude) && fmt.isFiniteNumber(item?.longitude);
const isReport = (report) =>
  UUID.test(report?.id) && (report.kind === "lost" || report.kind === "found") && hasPosition(report);
const isPet = (pet) => UUID.test(pet?.pet_id) && typeof pet.name === "string" && hasPosition(pet);
const isTyping = (node) => node instanceof HTMLElement && node.matches("input, textarea, select");

/** What a report is called: the dog's name, or what it looks like. */
const titleOf = (report) => report.pet_name || `${report.kind === "found" ? "Found dog" : "Lost dog"}, ${report.colors}`;

function pinIcon(kind, { selected = false } = {}) {
  const size = kind === "sighting" ? 28 : 34;
  return L.divIcon({
    className: "lf-pin-icon",
    html: h(
      "div",
      { className: `lf-pin lf-pin--${kind}${selected ? " is-selected" : ""}` },
      icon(PIN_ICON[kind], { size: kind === "sighting" ? 15 : 17 }),
    ),
    iconSize: [size, size],
    iconAnchor: [size / 2, size / 2],
  });
}

/**
 * Take the Lost & Found parameters out of the address bar: `action`
 * (`found` or `lost`), `view=community`, `report` and `token`. The token is a
 * secret, so it must not stay in the address bar or the history. Returns null
 * without any.
 */
export function consumeIntent() {
  const url = new URL(location.href);
  const take = (name) => {
    const value = url.searchParams.get(name);
    url.searchParams.delete(name);
    return value;
  };
  const [action, view, report, token] = ["action", "view", "report", "token"].map(take);
  const intent = {
    action: action === "found" || action === "lost" ? action : null,
    report: UUID.test(report ?? "") ? report.toLowerCase() : null,
  };
  if (url.href !== location.href) {
    const query = url.searchParams.toString();
    history.replaceState(null, "", `${url.pathname}${query ? `?${query}` : ""}${url.hash}`);
  }
  if (intent.report && token) rememberToken(intent.report, token);
  return intent.action || intent.report || view === "community" ? intent : null;
}

/**
 * @param {object} options
 * @param {object} options.api REST client.
 * @param {(container: HTMLElement) => L.Map} options.createMap A map with the app's tiles.
 * @param {() => object | null} options.getOwner The signed-in owner, or null.
 * @param {() => Array<{id, name, isLost, isPrivate, position}> | null} options.getPets
 *   The owner's pets, or null while they load.
 * @param {(deviceId: string) => Promise<boolean>} options.reportCollarLost
 *   Confirm and report a pet lost; resolves with whether it now is.
 * @param {(deviceId: string) => Promise<boolean>} options.markPetFound
 *   Clear the lost report of a pet of the owner.
 * @param {(intent: "lost" | null) => void} options.onSignIn Show the sign-in screen.
 * @param {(state: string, label: string) => void} options.onConnection
 */
export function createLostFound({
  api,
  createMap,
  getOwner,
  getPets,
  reportCollarLost,
  markPetFound,
  confirmAction,
  showToast,
  onSignIn,
  onConnection,
}) {
  const $ = (id) => document.getElementById(id);
  const el = {
    view: $("lostfound-view"),
    title: $("lostfound-title"),
    map: $("lostfound-map"),
    listPane: $("lostfound-list-pane"),
    detailPane: $("lostfound-detail-pane"),
    foundButton: $("report-found"),
    lostButton: $("report-lost"),
    filters: [...document.querySelectorAll("[data-lf-filter]")],
    counts: Object.fromEntries([...document.querySelectorAll("[data-lf-count]")].map((n) => [n.dataset.lfCount, n])),
    status: $("lostfound-status"),
    list: $("lostfound-list"),
    chooser: $("lost-chooser"),
    chooserList: $("lost-chooser-list"),
    chooserOther: $("lost-chooser-other"),
  };

  const s = {
    visible: false,
    /** report id -> report summary */
    reports: new Map(),
    /** pet id -> pet reported lost with its collar */
    pets: new Map(),
    loaded: false,
    loadError: null,
    /** A change arrived while the feed was loading: load it again. */
    dirty: false,
    loading: false,
    /** "all" | "lost" | "found" | "collar" */
    filter: "all",
    /** What the detail pane is about: { type: "report" | "pet", id }, or null. */
    selected: null,
    detail: null,
    detailRequest: 0,
    /** The reply form: what it will post, kept while the detail re-renders. */
    reply: null,
    flagged: new Set(),
    fitted: false,
    refreshTimer: null,
  };

  let map = null;
  let feedLayer = null;
  let threadLayer = null;
  /** "report:<id>" | "pet:<id>" -> marker */
  const markers = new Map();
  let draftMarker = null;

  // Map ----------------------------------------------------------------------------

  function ensureMap() {
    if (map) return;
    map = createMap(el.map);
    feedLayer = L.layerGroup().addTo(map);
    threadLayer = L.layerGroup().addTo(map);
    map.on("click", ({ latlng }) => {
      if (s.reply?.kind !== "sighting") return;
      const { lat, lng } = latlng.wrap();
      setSightingPin({ latitude: lat, longitude: lng });
    });
  }

  const isSelected = (type, id) => s.selected?.type === type && s.selected.id === id;

  function placeMarker(key, item, { kind, title, selected, onClick }) {
    let marker = markers.get(key);
    const signature = `${kind}|${selected}|${title}`;
    if (!marker) {
      marker = L.marker([item.latitude, item.longitude], { icon: pinIcon(kind, { selected }), title, alt: title });
      marker.lfSignature = signature;
      marker.on("click", onClick);
      markers.set(key, marker);
      marker.addTo(feedLayer);
    }
    marker.setLatLng([item.latitude, item.longitude]);
    if (marker.lfSignature !== signature) {
      marker.lfSignature = signature;
      marker.options.title = title;
      marker.options.alt = title;
      marker.setIcon(pinIcon(kind, { selected }));
      marker.setZIndexOffset(selected ? 1000 : 0);
    }
  }

  function renderMarkers() {
    if (!map) return;
    const wanted = new Set();
    for (const report of visibleReports()) {
      wanted.add(`report:${report.id}`);
      placeMarker(`report:${report.id}`, report, {
        kind: report.kind,
        title: `${KIND_LABEL[report.kind]}: ${titleOf(report)}`,
        selected: isSelected("report", report.id),
        onClick: () => openReport(report.id),
      });
    }
    for (const pet of visiblePets()) {
      wanted.add(`pet:${pet.pet_id}`);
      const linked = reportOfPet(pet.pet_id);
      placeMarker(`pet:${pet.pet_id}`, pet, {
        kind: "collar",
        title: `${KIND_LABEL.collar}: ${pet.name}`,
        selected: isSelected("pet", pet.pet_id),
        onClick: () => (linked ? openReport(linked.id) : openPet(pet.pet_id)),
      });
    }
    for (const [key, marker] of markers) {
      if (wanted.has(key)) continue;
      marker.remove();
      markers.delete(key);
    }
  }

  function fitFeed() {
    if (s.fitted || !s.loaded || !s.visible) return;
    const items = [...s.reports.values(), ...s.pets.values()];
    if (items.length === 0) return;
    s.fitted = true;
    if (s.selected) return;
    map.fitBounds(L.latLngBounds(items.map((item) => [item.latitude, item.longitude])), {
      padding: [40, 40],
      maxZoom: 14,
      animate: false,
    });
  }

  const focusOn = (item) => map?.setView([item.latitude, item.longitude], Math.max(map.getZoom(), FOCUS_ZOOM));

  /** Where the report form's map starts: this one, unless it shows half the world. */
  const formView = () => (map && map.getZoom() >= 9 ? { center: map.getCenter(), zoom: map.getZoom() } : null);

  // Feed ---------------------------------------------------------------------------

  const reportOfPet = (petId) => [...s.reports.values()].find((report) => report.linked_pet_id === petId) ?? null;
  const visibleReports = () =>
    [...s.reports.values()].filter((report) => s.filter === "all" || s.filter === report.kind);
  const visiblePets = () => (s.filter === "all" || s.filter === "collar" ? [...s.pets.values()] : []);

  async function loadFeed() {
    if (s.loading) {
      s.dirty = true;
      return;
    }
    s.loading = true;
    s.dirty = false;
    try {
      const feed = await api.listReports(FEED_LIMIT);
      s.reports = new Map((feed?.reports ?? []).filter(isReport).map((report) => [report.id, report]));
      s.pets = new Map((feed?.lost_pets ?? []).filter(isPet).map((pet) => [pet.pet_id, pet]));
      s.loaded = true;
      s.loadError = null;
    } catch (error) {
      s.loadError = error.message;
    }
    s.loading = false;
    render();
    fitFeed();
    if (s.dirty && !s.loadError) loadFeed();
  }

  function card({ kind, title, meta, text, photo, mine, onClick }) {
    return h(
      "li",
      {},
      h(
        "button",
        { type: "button", className: `lf-card lf-card--${kind}`, onclick: onClick },
        h(
          "span",
          { className: "lf-card__media" },
          photo ? h("img", { src: photo, alt: "", loading: "lazy" }) : icon(PIN_ICON[kind], { size: 26 }),
        ),
        h(
          "span",
          { className: "lf-card__body" },
          h(
            "span",
            { className: "lf-card__badges" },
            h("span", { className: `lf-badge lf-badge--${kind}` }, KIND_LABEL[kind]),
            mine ? h("span", { className: "lf-badge" }, "Yours") : null,
          ),
          h("strong", { className: "lf-card__title" }, title),
          text ? h("span", { className: "lf-card__text" }, text) : null,
          h("span", { className: "lf-card__meta" }, meta),
        ),
      ),
    );
  }

  const photoUrl = (reportId, photo) =>
    UUID.test(photo?.id) ? `/api/v1/community/reports/${reportId}/photos/${photo.id}` : null;

  function reportCard(report) {
    const comments = report.update_count === 1 ? "1 update" : `${report.update_count} updates`;
    return card({
      kind: report.kind,
      title: titleOf(report),
      text: [label(SIZES, report.size), report.breed, report.colors].filter(Boolean).join(" · "),
      meta: [
        `${report.kind === "found" ? "Found" : "Last seen"} ${fmt.formatAgo(report.observed_at)}`,
        report.location_note,
        report.update_count > 0 ? comments : null,
      ]
        .filter(Boolean)
        .join(" · "),
      photo: report.photos?.length ? photoUrl(report.id, report.photos[0]) : null,
      mine: managementToken(report.id) !== null,
      onClick: () => openReport(report.id, { focus: true }),
    });
  }

  function petCard(pet) {
    return card({
      kind: "collar",
      title: pet.name,
      text: "Its collar is sharing its position",
      meta: `Position from ${fmt.formatAgo(pet.recorded_at)}`,
      photo: null,
      mine: false,
      onClick: () => openPet(pet.pet_id, { focus: true }),
    });
  }

  function renderList() {
    const reports = visibleReports();
    // A pet with a report of its own is listed once, as the report.
    const pets = visiblePets().filter((pet) => s.filter === "collar" || !reportOfPet(pet.pet_id));
    const count = (kind) => [...s.reports.values()].filter((report) => report.kind === kind).length;
    el.counts.lost.textContent = String(count("lost"));
    el.counts.found.textContent = String(count("found"));
    el.counts.collar.textContent = String(s.pets.size);
    for (const button of el.filters) button.setAttribute("aria-pressed", String(button.dataset.lfFilter === s.filter));

    el.list.replaceChildren(...pets.map(petCard), ...reports.map(reportCard));
    const empty = pets.length + reports.length === 0;
    el.status.hidden = !(s.loadError || !s.loaded || empty);
    el.status.textContent = s.loadError
      ? `Could not load the reports (${s.loadError}). Retrying...`
      : !s.loaded
        ? "Loading reports..."
        : s.filter === "all"
          ? "No lost or found dogs right now. Be the first to post one."
          : "Nothing here right now.";
  }

  function render() {
    renderList();
    renderMarkers();
  }

  for (const button of el.filters) {
    button.addEventListener("click", () => {
      s.filter = button.dataset.lfFilter;
      render();
    });
  }

  // Detail --------------------------------------------------------------------------

  function setAddress(reportId) {
    const url = new URL(location.href);
    if (reportId) url.searchParams.set("report", reportId);
    else url.searchParams.delete("report");
    history.replaceState(null, "", `${url.pathname}${url.search}${url.hash}`);
  }

  function select(selected) {
    s.selected = selected;
    s.detail = null;
    s.reply = null;
    s.detailRequest++;
    setDraftMarker(null);
    threadLayer?.clearLayers();
    setAddress(selected?.type === "report" ? selected.id : null);
    el.listPane.hidden = selected !== null;
    el.detailPane.hidden = selected === null;
    el.detailPane.scrollTop = 0;
  }

  function closeDetail() {
    select(null);
    el.detailPane.replaceChildren();
    render();
    el.title.focus({ preventScroll: true });
  }

  function openPet(petId, { focus = false } = {}) {
    const pet = s.pets.get(petId);
    if (!pet) return;
    select({ type: "pet", id: petId });
    if (focus) focusOn(pet);
    render();
    renderPetDetail(pet);
    focusDetail();
  }

  async function openReport(reportId, { focus = false } = {}) {
    select({ type: "report", id: reportId });
    const known = s.reports.get(reportId);
    if (known && focus) focusOn(known);
    render();
    el.detailPane.replaceChildren(backButton(), h("p", { className: "lf-status", role: "status" }, "Loading..."));
    focusDetail();
    await loadDetail({ focus: focus || !known });
  }

  const focusDetail = () => el.detailPane.querySelector("button")?.focus({ preventScroll: true });

  async function loadDetail({ focus = false } = {}) {
    const { id } = s.selected;
    const request = ++s.detailRequest;
    try {
      const { report } = await api.getReport(id, managementToken(id));
      if (request !== s.detailRequest) return;
      if (!isReport(report)) throw new Error("Unexpected response");
      const first = s.detail === null;
      s.detail = report;
      if (focus) focusOn(report);
      renderDetail();
      if (first) focusDetail();
    } catch (error) {
      if (request !== s.detailRequest) return;
      if (error.status === 404) forgetToken(id);
      // A failed refresh keeps what is shown.
      if (s.detail && error.status !== 404) return;
      s.detail = null;
      threadLayer.clearLayers();
      el.detailPane.replaceChildren(
        backButton(),
        h(
          "p",
          { className: "lf-status", role: "status" },
          error.status === 404 ? "This report is no longer available." : `Could not load this report: ${error.message}`,
        ),
      );
    }
  }

  const backButton = () =>
    h(
      "button",
      { type: "button", className: "btn btn--ghost lf-back", onclick: closeDetail },
      icon("arrowLeft"),
      "All reports",
    );

  function renderPetDetail(pet) {
    el.detailPane.replaceChildren(
      backButton(),
      h("div", { className: "lf-card__badges" }, h("span", { className: "lf-badge lf-badge--collar" }, KIND_LABEL.collar)),
      h("h3", { className: "lf-detail__title" }, pet.name),
      h(
        "p",
        { className: "lf-detail__text" },
        `${pet.name}'s owner reported it lost, and its collar is sharing where it is until it is found.`,
      ),
      h("p", { className: "lf-detail__meta" }, `Position from ${fmt.formatAgo(pet.recorded_at)}`),
      h(
        "div",
        { className: "lf-detail__actions" },
        h("button", { type: "button", className: "btn", onclick: () => focusOn(pet) }, icon("map"), "Show on map"),
        h(
          "button",
          { type: "button", className: "btn btn--found", onclick: () => reportForm.open("found") },
          icon("paw"),
          "I found this dog",
        ),
      ),
    );
  }

  function contactLink(info) {
    if (EMAIL.test(info)) return h("a", { href: `mailto:${info}` }, info);
    if (PHONE.test(info)) return h("a", { href: `tel:${info.replace(/[^\d+]/g, "")}` }, info);
    return h("span", {}, info);
  }

  const fact = (term, value) => (value ? h("div", {}, h("dt", {}, term), h("dd", {}, value)) : null);

  function renderDetail() {
    const report = s.detail;
    const active = report.status === "active";
    const photos = (report.photos ?? []).map((photo) => photoUrl(report.id, photo)).filter(Boolean);
    const collar = s.pets.get(report.linked_pet_id);
    const focused = document.activeElement?.closest?.("[data-lf-field]");
    const draftFocus = focused?.dataset.lfField;
    const caret = focused?.selectionStart ?? null;
    const scroll = el.detailPane.scrollTop;

    el.detailPane.replaceChildren(
      ...[
        backButton(),
        h(
          "div",
          { className: "lf-card__badges" },
          h("span", { className: `lf-badge lf-badge--${report.kind}` }, KIND_LABEL[report.kind]),
          report.status === "reunited" ? h("span", { className: "lf-badge lf-badge--done" }, "Reunited") : null,
          report.status === "expired" ? h("span", { className: "lf-badge" }, "Expired") : null,
        ),
        h("h3", { className: "lf-detail__title" }, titleOf(report)),
        photos.length
          ? h(
              "ul",
              { className: "lf-gallery" },
              photos.map((url, index) =>
                h(
                  "li",
                  {},
                  h(
                    "a",
                    { href: url, target: "_blank", rel: "noopener" },
                    h("img", { src: url, alt: `${titleOf(report)}, photo ${index + 1}` }),
                  ),
                ),
              ),
            )
          : null,
        h("p", { className: "lf-detail__text" }, report.description),
        h(
          "dl",
          { className: "facts lf-facts" },
          fact(report.kind === "found" ? "Found" : "Last seen", fmt.formatTime(report.observed_at).slice(0, 16)),
          fact("Where", report.location_note),
          fact("Size", label(SIZES, report.size)),
          fact("Colors", report.colors),
          fact("Breed", report.breed),
          fact("Collar", label(COLLARS, report.has_collar)),
          fact("Now", label(CUSTODY, report.custody_state)),
        ),
        report.contact_name || report.contact_info
          ? h(
              "div",
              { className: "lf-contact" },
              icon("users", { size: 18 }),
              h(
                "p",
                {},
                h("strong", {}, report.contact_name || "Contact"),
                report.contact_info ? contactLink(report.contact_info) : null,
              ),
            )
          : null,
        collar
          ? h(
              "button",
              { type: "button", className: "btn btn--soft", onclick: () => focusOn(collar) },
              icon("radio"),
              `Collar position from ${fmt.formatAgo(collar.recorded_at)}`,
            )
          : null,
        h(
          "div",
          { className: "lf-detail__actions" },
          report.can_manage && report.status !== "reunited"
            ? h("button", { type: "button", className: "btn btn--found", onclick: markReunited }, icon("check"), "Mark Reunited")
            : null,
          h("button", { type: "button", className: "btn", onclick: () => focusOn(report) }, icon("map"), "Show on map"),
          h("button", { type: "button", className: "btn", onclick: shareReport }, icon("copy"), "Copy link"),
          active && !report.can_manage
            ? h(
                "button",
                { type: "button", className: "btn btn--ghost", disabled: s.flagged.has(report.id), onclick: flagReport },
                icon("siren"),
                s.flagged.has(report.id) ? "Flagged" : "Flag",
              )
            : null,
        ),
        h("h4", { className: "lf-thread__title" }, "Comments and sightings"),
        renderThread(report),
        active ? renderReply(report) : null,
      ].filter(Boolean),
    );
    el.detailPane.scrollTop = scroll;
    // A live update must not interrupt somebody who is writing.
    const field = draftFocus && el.detailPane.querySelector(`[data-lf-field="${draftFocus}"]`);
    field?.focus({ preventScroll: true });
    if (field && caret !== null) field.setSelectionRange?.(caret, caret);
  }

  function renderThread(report) {
    threadLayer.clearLayers();
    const updates = report.updates ?? [];
    if (updates.length === 0) return h("p", { className: "lf-status" }, "Nothing yet. Seen this dog? Say so below.");
    return h(
      "ol",
      { className: "lf-thread" },
      updates.map((update) => {
        const sighting = update.kind === "sighting" && hasPosition(update);
        if (sighting) {
          L.marker([update.latitude, update.longitude], {
            icon: pinIcon("sighting"),
            title: `Sighting by ${update.author_name}`,
            alt: "Sighting",
          }).addTo(threadLayer);
        }
        return h(
          "li",
          { className: `lf-update lf-update--${sighting ? "sighting" : "note"}` },
          h(
            "p",
            { className: "lf-update__head" },
            h("strong", {}, update.author_name),
            sighting ? h("span", { className: "lf-badge lf-badge--sighting" }, "Sighting") : null,
            h("span", { className: "lf-update__time" }, fmt.formatAgo(sighting ? update.observed_at : update.created_at)),
          ),
          h("p", { className: "lf-detail__text" }, update.body),
          sighting
            ? h("button", { type: "button", className: "link-btn", onclick: () => focusOn(update) }, "Show sighting on map")
            : null,
          update.kind === "match_link" ? linkedReport(update.linked_report) : null,
        );
      }),
    );
  }

  function linkedReport(linked) {
    if (!UUID.test(linked?.id)) return h("p", { className: "lf-update__time" }, "The linked report was removed.");
    const kind = linked.kind === "found" ? "found" : "lost";
    return h(
      "button",
      { type: "button", className: "btn btn--sm", onclick: () => openReport(linked.id, { focus: true }) },
      h("span", { className: `lf-badge lf-badge--${kind}` }, KIND_LABEL[kind]),
      linked.pet_name || "Could be the same dog",
    );
  }

  // Replies --------------------------------------------------------------------------

  const AUTHOR_KEY = "internet-of-dogs:author-name";

  function savedAuthor() {
    try {
      return localStorage.getItem(AUTHOR_KEY) ?? "";
    } catch {
      return "";
    }
  }

  function setDraftMarker(position) {
    draftMarker?.remove();
    draftMarker = null;
    if (!position) return;
    draftMarker = L.marker([position.latitude, position.longitude], { icon: pinIcon("draft"), alt: "Your sighting" });
    draftMarker.addTo(map);
  }

  function setSightingPin(position) {
    if (!s.reply) return;
    s.reply.position = position;
    s.reply.error = null;
    setDraftMarker(position);
    renderDetail();
  }

  const pinText = (position) =>
    position
      ? `Pin at ${fmt.formatLatLng(position.latitude, position.longitude, 5)}. Click the map to move it.`
      : "Click the map where you saw the dog.";

  /** Active reports of the other kind, nearest first. */
  const linkCandidates = (report) =>
    [...s.reports.values()]
      .filter((other) => other.kind !== report.kind)
      .map((other) => ({
        other,
        meters: fmt.distanceMeters(report.latitude, report.longitude, other.latitude, other.longitude),
      }))
      .sort((a, b) => a.meters - b.meters);

  function renderReply(report) {
    s.reply ??= { kind: "comment", author: savedAuthor(), body: "", link: "", position: null, busy: false, error: null };
    const reply = s.reply;
    const field = (name, tag, props) =>
      h(tag, { "data-lf-field": name, ...props, oninput: (event) => (reply[name] = event.target.value) });
    const choose = (kind) => () => {
      reply.kind = kind;
      reply.error = null;
      setDraftMarker(kind === "sighting" ? reply.position : null);
      renderDetail();
    };
    const other = report.kind === "found" ? "lost" : "found";
    const candidates = reply.kind === "match_link" ? linkCandidates(report) : [];

    const body = field("body", "textarea", {
      rows: 3,
      maxlength: 600,
      required: true,
      placeholder: reply.kind === "sighting" ? "What was it doing? Which way did it go?" : "Write something helpful",
      "aria-label": "Message",
    });
    body.value = reply.body;
    const author = field("author", "input", { type: "text", maxlength: 60, autocomplete: "nickname" });
    author.value = reply.author;
    const link = field("link", "select", { "aria-label": `Matching ${other} report` });
    link.append(
      h("option", { value: "" }, candidates.length ? `Choose the ${other} report` : `There are no ${other} reports`),
      ...candidates.map(({ other: match, meters }) =>
        h("option", { value: match.id }, `${titleOf(match)} · ${fmt.formatDistance(meters)} away`),
      ),
    );
    link.value = candidates.some(({ other: match }) => match.id === reply.link) ? reply.link : "";

    return h(
      "form",
      {
        className: "lf-reply",
        novalidate: true,
        onsubmit: (event) => {
          event.preventDefault();
          sendReply();
        },
      },
      h(
        "div",
        { className: "segmented", role: "group", "aria-label": "What to add" },
        [
          ["comment", "Comment"],
          ["sighting", "I saw it"],
          ["match_link", "Same dog"],
        ].map(([kind, text]) =>
          h("button", { type: "button", "aria-pressed": String(reply.kind === kind), onclick: choose(kind) }, text),
        ),
      ),
      reply.kind === "sighting"
        ? h(
            "div",
            { className: "lf-reply__pin" },
            h("p", { role: "status" }, pinText(reply.position)),
            h(
              "div",
              { className: "lf-reply__buttons" },
              h("button", { type: "button", className: "btn btn--sm", onclick: useMyLocation }, icon("locate"), "Use current location"),
              h(
                "button",
                {
                  type: "button",
                  className: "btn btn--sm",
                  onclick: () => {
                    const { lat, lng } = map.getCenter().wrap();
                    setSightingPin({ latitude: lat, longitude: lng });
                  },
                },
                "Use map center",
              ),
            ),
          )
        : null,
      reply.kind === "match_link"
        ? h("p", { className: "input-hint" }, `Is this the same dog as a ${other} report? Link them so both people see it.`)
        : null,
      reply.kind === "match_link" ? link : null,
      body,
      h("label", { className: "input-group" }, h("span", {}, getOwner() ? "Your name (optional)" : "Your name"), author),
      h("p", { className: "input-hint" }, "Everyone can read this, with your name."),
      reply.error ? h("p", { className: "form-error", role: "alert" }, reply.error) : null,
      h(
        "button",
        { type: "submit", className: "btn btn--primary", disabled: reply.busy },
        reply.busy ? "Posting..." : reply.kind === "sighting" ? "Post sighting" : reply.kind === "match_link" ? "Link reports" : "Post comment",
      ),
    );
  }

  async function useMyLocation() {
    const reply = s.reply;
    try {
      const position = await currentPosition();
      if (reply !== s.reply || reply.kind !== "sighting") return;
      setSightingPin(position);
      focusOn(position);
    } catch (error) {
      showToast(error.message, { tone: "warning" });
    }
  }

  async function sendReply() {
    const reply = s.reply;
    const report = s.detail;
    if (!reply || reply.busy) return;
    const author = reply.author.trim();
    const problem =
      reply.kind === "sighting" && !reply.position
        ? "Click the map where you saw the dog."
        : reply.kind === "match_link" && !reply.link
          ? "Choose the report to link."
          : !reply.body.trim()
            ? "Write a message."
            : !author && !getOwner()
              ? "Enter your name."
              : null;
    if (problem) {
      reply.error = problem;
      renderDetail();
      return;
    }
    const body = { kind: reply.kind, body: reply.body.trim(), author_name: author || null };
    if (reply.kind === "sighting") Object.assign(body, reply.position);
    if (reply.kind === "match_link") body.linked_report_id = reply.link;

    reply.busy = true;
    reply.error = null;
    renderDetail();
    try {
      await api.addReportUpdate(report.id, body);
    } catch (error) {
      reply.busy = false;
      reply.error = describeWriteError(error);
      if (s.reply === reply) renderDetail();
      return;
    }
    try {
      if (author) localStorage.setItem(AUTHOR_KEY, author);
    } catch {
      // Only a convenience.
    }
    if (s.reply !== reply) return;
    s.reply = null;
    setDraftMarker(null);
    await loadDetail();
  }

  // Actions on a report ------------------------------------------------------------------

  async function markReunited() {
    const report = s.detail;
    const confirmed = await confirmAction({
      title: "Back home?",
      message: "This closes the report: it leaves the map and its contact details are hidden.",
      confirmLabel: "Mark Reunited",
      tone: "found",
    });
    if (!confirmed || s.detail?.id !== report.id) return;
    try {
      const { report: resolved } = await api.resolveReport(report.id, managementToken(report.id));
      s.reports.delete(report.id);
      if (s.selected?.id === report.id) s.detail = resolved;
      showToast("Marked as reunited. We are happy for you!", { tone: "success" });
    } catch (error) {
      showToast(`Could not close the report: ${describeWriteError(error)}`, { tone: "danger" });
      return;
    }
    render();
    if (s.detail?.id === report.id) renderDetail();
    // The collar has a lost report of its own.
    const pet = getPets()?.find((candidate) => candidate.id === report.linked_pet_id);
    if (pet?.isLost) await markPetFound(pet.id);
  }

  async function flagReport() {
    const { id } = s.detail;
    const confirmed = await confirmAction({
      title: "Flag this report?",
      message: "Flag spam, scams or abuse. An administrator will review it.",
      confirmLabel: "Flag report",
    });
    if (!confirmed) return;
    try {
      await api.flagReport(id);
      s.flagged.add(id);
      showToast("Thank you. An administrator will review this report.", { tone: "success" });
    } catch (error) {
      showToast(`Could not flag the report: ${describeWriteError(error)}`, { tone: "danger" });
    }
    if (s.detail?.id === id) renderDetail();
  }

  async function shareReport() {
    const copied = await copyText(reportLink(s.detail.id));
    showToast(copied ? "Link copied." : "Copy is blocked here: copy the address bar instead.", {
      tone: copied ? "success" : "warning",
    });
  }

  // Posting a report ------------------------------------------------------------------------

  const manageDialog = createManageDialog();

  const reportForm = createReportForm({
    api,
    createMap,
    isSignedIn: () => getOwner() !== null,
    initialView: formView,
    onCreated: async ({ report, management_token: token }) => {
      s.reports.set(report.id, report);
      if (token) await manageDialog.show(report.id, token, { remembered: rememberToken(report.id, token) });
      else showToast("Your report is on the map.", { tone: "success" });
      openReport(report.id, { focus: true });
    },
  });

  /** "My dog is lost": owners pick one of their pets first, if they have any. */
  function startLost() {
    if (!getOwner() || getPets()?.length === 0) {
      reportForm.open("lost");
      return;
    }
    renderChooser();
    if (!el.chooser.open) el.chooser.showModal();
  }

  function renderChooser() {
    const pets = getPets();
    el.chooserList.replaceChildren(
      ...(pets === null
        ? [h("li", { className: "lf-status" }, "Loading your pets...")]
        : pets.map((pet) => {
            const existing = reportOfPet(pet.id);
            return h(
              "li",
              {},
              h(
                "button",
                { type: "button", className: "lf-choice", onclick: () => reportPet(pet, existing) },
                icon("paw", { size: 20 }),
                h("strong", {}, pet.name),
                h(
                  "span",
                  {},
                  existing ? "See its report" : pet.isLost ? "Already lost: add photos" : "Start live tracking",
                ),
              ),
            );
          })),
    );
  }

  async function reportPet(pet, existing) {
    el.chooser.close();
    if (existing) {
      openReport(existing.id, { focus: true });
      return;
    }
    if (!pet.isLost && !(await reportCollarLost(pet.id))) return;
    loadFeed();
    // A private pet's position is not on any map: leave the pin to its owner.
    reportForm.open("lost", { linked: pet, position: pet.isPrivate ? null : pet.position });
  }

  el.foundButton.addEventListener("click", () => reportForm.open("found"));
  el.lostButton.addEventListener("click", startLost);
  el.chooserOther.addEventListener("click", () => {
    el.chooser.close();
    reportForm.open("lost");
  });
  el.chooser.addEventListener("click", (event) => {
    if (event.target === el.chooser) el.chooser.close();
  });
  for (const button of document.querySelectorAll("[data-lf-sign-in]")) {
    button.addEventListener("click", () => {
      button.closest("dialog")?.close();
      onSignIn("lost");
    });
  }

  // Live updates ------------------------------------------------------------------------------

  const socket = { current: null, delay: RECONNECT_MIN_MS, timer: null };

  function connect() {
    clearTimeout(socket.timer);
    if (socket.current || !s.visible) return;
    const scheme = location.protocol === "https:" ? "wss:" : "ws:";
    const ws = new WebSocket(`${scheme}//${location.host}/api/v1/community/ws`);
    socket.current = ws;
    ws.addEventListener("message", (event) => {
      if (socket.current === ws) onFrame(event.data);
    });
    ws.addEventListener("close", () => {
      if (socket.current !== ws) return;
      socket.current = null;
      onConnection("reconnecting", "Reconnecting...");
      socket.timer = setTimeout(connect, socket.delay * (0.8 + Math.random() * 0.4));
      socket.delay = Math.min(socket.delay * 2, RECONNECT_MAX_MS);
    });
  }

  function disconnect() {
    clearTimeout(socket.timer);
    const ws = socket.current;
    socket.current = null;
    ws?.close();
    socket.delay = RECONNECT_MIN_MS;
  }

  function onFrame(data) {
    let message;
    try {
      message = JSON.parse(data);
    } catch {
      return;
    }
    switch (message?.type) {
      case "connected":
        socket.delay = RECONNECT_MIN_MS;
        onConnection("connected", "Live");
        loadFeed();
        refreshDetail();
        return;
      case "community_report_created":
      case "community_report_updated":
        if (!isReport(message.report)) return;
        s.reports.set(message.report.id, message.report);
        if (isSelected("report", message.report.id)) refreshDetail();
        break;
      case "community_report_resolved":
        s.reports.delete(message.report_id);
        if (isSelected("report", message.report_id)) refreshDetail();
        break;
      case "community_report_update_added": {
        const report = s.reports.get(message.report_id);
        if (report) s.reports.set(report.id, { ...report, update_count: report.update_count + 1 });
        const ends = [message.report_id, message.update?.linked_report?.id];
        if (s.selected?.type === "report" && ends.includes(s.selected.id)) refreshDetail();
        break;
      }
      default:
        return;
    }
    // The feed being loaded may be from before this event.
    if (s.loading) s.dirty = true;
    render();
  }

  /** Reload the open report, once nobody is in the middle of writing. */
  function refreshDetail() {
    if (s.selected?.type === "report" && s.detail && !s.reply?.busy) loadDetail();
  }

  setInterval(() => {
    if (socket.current?.readyState === WebSocket.OPEN) socket.current.send("ping");
  }, PING_MS);

  window.addEventListener("online", () => {
    if (!s.visible) return;
    socket.delay = RECONNECT_MIN_MS;
    connect();
    loadFeed();
  });

  // View ---------------------------------------------------------------------------------------

  /** The app switched to this view (after it was laid out) or away from it. */
  function setVisible(visible) {
    if (visible) {
      ensureMap();
      map.invalidateSize({ animate: false });
      requestAnimationFrame(() => map.invalidateSize());
    }
    if (visible === s.visible) return;
    s.visible = visible;
    clearInterval(s.refreshTimer);
    if (visible) {
      loadFeed();
      connect();
      s.refreshTimer = setInterval(loadFeed, REFRESH_MS);
    } else {
      disconnect();
      setAddress(null);
    }
  }

  /** Do what a link asked for (`consumeIntent`), once the view is visible. */
  function run(intent) {
    if (intent.report) openReport(intent.report, { focus: true });
    if (intent.action === "found") reportForm.open("found");
    else if (intent.action === "lost") startLost();
  }

  render();

  return {
    setVisible,
    run,
    title: el.title,
    /** The owner signed in or out: what they may manage changed. */
    onSessionChange() {
      if (!s.visible) return;
      if (socket.current?.readyState === WebSocket.OPEN) onConnection("connected", "Live");
      s.reply = null;
      setDraftMarker(null);
      refreshDetail();
    },
    /** The owner's pets loaded or changed. */
    onPetsChange() {
      if (!el.chooser.open) return;
      if (getPets()?.length !== 0) {
        renderChooser();
        return;
      }
      // They turned out to have none: there is nothing to choose.
      el.chooser.close();
      reportForm.open("lost");
    },
    /** Leave the open report. False when none is open. */
    back() {
      if (!s.visible || !s.selected || isTyping(document.activeElement)) return false;
      closeDetail();
      return true;
    },
  };
}
