// The "I found a lost dog" / "My dog is lost" form, its location picker and
// photos, and the one-time manage link a visitor gets for their report.
//
// Photos are redrawn on a canvas before they leave the browser: that turns
// them upright, shrinks them, and leaves the camera's metadata (GPS
// included) behind. The server strips metadata again on its own.
//
// Security: everything is rendered through the `h` helper or `textContent`.

import { copyText, h, icon } from "./dom.js";
import * as fmt from "./format.js";

export const MAX_PHOTOS = 3;
const MAX_PHOTO_BYTES = 2 * 1024 * 1024;
/** The longest side of an uploaded photo, in pixels: tried in order until one fits. */
const PHOTO_SIDES = [1600, 1200, 800];
const PHOTO_QUALITY = 0.82;
const PICKER_ZOOM = 16;
/** Below this zoom a click is off by blocks or more: it also zooms in, to be refined. */
const PRECISE_ZOOM = 14;

/** The bytes of a base64 string. */
const base64Bytes = (data) => Math.floor((data.length * 3) / 4) - (data.endsWith("==") ? 2 : data.endsWith("=") ? 1 : 0);

/** Read an image file as `{content_type, data_base64, url}`: an upright JPEG of at most 2 MiB. */
async function preparePhoto(file) {
  let bitmap;
  try {
    bitmap = await createImageBitmap(file, { imageOrientation: "from-image" });
  } catch {
    throw new Error(`${file.name} could not be read as a photo. Use a JPEG, PNG or WebP image.`);
  }
  try {
    for (const side of PHOTO_SIDES) {
      const scale = Math.min(1, side / Math.max(bitmap.width, bitmap.height));
      const canvas = document.createElement("canvas");
      canvas.width = Math.max(1, Math.round(bitmap.width * scale));
      canvas.height = Math.max(1, Math.round(bitmap.height * scale));
      const context = canvas.getContext("2d");
      // JPEG has no transparency: without this it would turn black.
      context.fillStyle = "#fff";
      context.fillRect(0, 0, canvas.width, canvas.height);
      context.drawImage(bitmap, 0, 0, canvas.width, canvas.height);
      const url = canvas.toDataURL("image/jpeg", PHOTO_QUALITY);
      const data = url.slice(url.indexOf(",") + 1);
      if (url.startsWith("data:image/jpeg;base64,") && base64Bytes(data) <= MAX_PHOTO_BYTES) {
        return { content_type: "image/jpeg", data_base64: data, url };
      }
    }
  } finally {
    bitmap.close();
  }
  throw new Error(`${file.name} is too large. Choose a smaller photo.`);
}

/** The browser's position, as a promise. */
export function currentPosition() {
  return new Promise((resolve, reject) => {
    if (!navigator.geolocation) {
      reject(new Error("This browser cannot share its location. Click the map instead."));
      return;
    }
    navigator.geolocation.getCurrentPosition(
      ({ coords }) => resolve({ latitude: coords.latitude, longitude: coords.longitude }),
      () => reject(new Error("Your location is not available. Click the map instead.")),
      { enableHighAccuracy: true, timeout: 10_000, maximumAge: 60_000 },
    );
  });
}

/** What a failed write means to the person who made it. */
export function describeWriteError(error) {
  if (error.status === 429) {
    const minutes = Math.max(1, Math.ceil((error.retryAfter ?? 60) / 60));
    return `Too many posts from here. Try again in ${minutes} min.`;
  }
  if (error.status === 413) return "The photos are too large. Remove one and try again.";
  return error.message;
}

const COPY = {
  found: {
    title: "I found a lost dog",
    lead: "Tell the neighborhood where and when you found it, so its family can get in touch.",
    where: "Where did you find it?",
    when: "When did you find it?",
    description: "Behavior, tags, marks, and how it is doing",
    submit: "Post found dog",
  },
  lost: {
    title: "My dog is lost",
    lead: "Post where you last saw your dog, so neighbors can look out for it.",
    where: "Where was it last seen?",
    when: "When was it last seen?",
    description: "Behavior, marks, and whether to approach it",
    submit: "Post lost dog",
  },
};

/**
 * @param {object} options
 * @param {object} options.api REST client.
 * @param {(container: HTMLElement) => L.Map} options.createMap A map with the app's tiles.
 * @param {() => boolean} options.isSignedIn
 * @param {() => {center: L.LatLng, zoom: number} | null} options.initialView Where the picker starts.
 * @param {(created: {report: object, management_token?: string}) => void} options.onCreated
 */
export function createReportForm({ api, createMap, isSignedIn, initialView, onCreated }) {
  const $ = (id) => document.getElementById(id);
  const el = {
    dialog: $("report-dialog"),
    form: $("report-form"),
    title: $("report-dialog-title"),
    lead: $("report-dialog-lead"),
    whereLabel: $("report-where-label"),
    map: $("report-map"),
    locate: $("report-locate"),
    center: $("report-center"),
    position: $("report-position"),
    note: $("report-location-note"),
    whenLabel: $("report-when-label"),
    when: $("report-when"),
    nameField: $("report-name-field"),
    nameLabel: $("report-name-label"),
    name: $("report-pet-name"),
    size: $("report-size"),
    colors: $("report-colors"),
    breed: $("report-breed"),
    collar: $("report-collar"),
    custodyField: $("report-custody-field"),
    custody: $("report-custody"),
    description: $("report-description"),
    photoInput: $("report-photo-input"),
    photoAdd: $("report-photo-add"),
    photos: $("report-photos"),
    contactName: $("report-contact-name"),
    contactLabel: $("report-contact-label"),
    contact: $("report-contact"),
    signIn: $("report-sign-in"),
    error: $("report-error"),
    submit: $("report-submit"),
  };

  const s = {
    kind: "found",
    /** The registered pet the report is about: { id, name }, or null. */
    linked: null,
    position: null,
    photos: [],
    busy: false,
    /** Bumped when the form opens or closes: late results of the previous one are dropped. */
    session: 0,
  };
  let map = null;
  let marker = null;

  // Location ---------------------------------------------------------------------

  function setPosition(position, { center = false } = {}) {
    s.position = position;
    const latlng = position && [position.latitude, position.longitude];
    if (!position) {
      marker?.remove();
      marker = null;
    } else if (marker) {
      marker.setLatLng(latlng);
    } else {
      marker = L.marker(latlng, {
        draggable: true,
        autoPan: true,
        alt: "Report location",
        icon: L.divIcon({
          className: "lf-pin-icon",
          html: h("div", { className: "lf-pin lf-pin--draft" }, icon("pin", { size: 18 })),
          iconSize: [36, 36],
          iconAnchor: [18, 18],
        }),
      }).addTo(map);
      marker.on("dragend", () => {
        const { lat, lng } = marker.getLatLng().wrap();
        setPosition({ latitude: lat, longitude: lng });
      });
    }
    if (position) setError(null);
    if (center && position) map.setView(latlng, Math.max(map.getZoom(), PICKER_ZOOM));
    el.position.textContent = position
      ? `Pin at ${fmt.formatLatLng(position.latitude, position.longitude, 5)}. Drag it or click the map to move it.`
      : "Click the map to drop a pin.";
  }

  function ensureMap() {
    if (map) return;
    map = createMap(el.map);
    map.on("click", ({ latlng }) => {
      const { lat, lng } = latlng.wrap();
      setPosition({ latitude: lat, longitude: lng });
      if (map.getZoom() < PRECISE_ZOOM) map.setView([lat, lng], Math.min(map.getZoom() + 4, PICKER_ZOOM));
    });
  }

  el.locate.addEventListener("click", async () => {
    const session = s.session;
    el.locate.disabled = true;
    try {
      const position = await currentPosition();
      if (session === s.session) setPosition(position, { center: true });
    } catch (error) {
      if (session === s.session) el.position.textContent = error.message;
    } finally {
      el.locate.disabled = false;
    }
  });

  // The keyboard's way to drop a pin: move the map with the arrows, then this.
  el.center.addEventListener("click", () => {
    const { lat, lng } = map.getCenter().wrap();
    setPosition({ latitude: lat, longitude: lng });
  });

  // Photos -----------------------------------------------------------------------

  function renderPhotos() {
    el.photos.replaceChildren(
      ...s.photos.map((photo, index) =>
        h(
          "li",
          { className: "lf-photo" },
          h("img", { src: photo.url, alt: `Photo ${index + 1}` }),
          h(
            "button",
            {
              type: "button",
              className: "lf-photo__remove",
              "aria-label": `Remove photo ${index + 1}`,
              onclick: () => {
                s.photos = s.photos.filter((other) => other !== photo);
                renderPhotos();
              },
            },
            icon("x", { size: 14 }),
          ),
        ),
      ),
    );
    el.photos.hidden = s.photos.length === 0;
    el.photoAdd.disabled = s.photos.length >= MAX_PHOTOS;
  }

  el.photoAdd.addEventListener("click", () => el.photoInput.click());
  el.photoInput.addEventListener("change", async () => {
    const files = [...el.photoInput.files];
    // So that choosing the same file again fires `change`.
    el.photoInput.value = "";
    const session = s.session;
    const room = MAX_PHOTOS - s.photos.length;
    setError(files.length > room ? `A report can have at most ${MAX_PHOTOS} photos.` : null);
    for (const file of files.slice(0, room)) {
      try {
        const photo = await preparePhoto(file);
        if (session !== s.session) return;
        s.photos = [...s.photos, photo].slice(0, MAX_PHOTOS);
        renderPhotos();
      } catch (error) {
        if (session === s.session) setError(error.message);
      }
    }
  });

  // The form -----------------------------------------------------------------------

  function setError(message) {
    el.error.textContent = message ?? "";
    el.error.hidden = !message;
    if (message) el.error.scrollIntoView({ block: "nearest" });
  }

  function setBusy(busy) {
    s.busy = busy;
    el.submit.disabled = busy;
    el.submit.textContent = busy ? "Posting..." : COPY[s.kind].submit;
    el.form.setAttribute("aria-busy", String(busy));
  }

  /**
   * Open the form for a `"found"` or `"lost"` report. `linked` is a
   * registered pet (`{id, name}`) to report, `position` where to put the pin.
   */
  function open(kind, { linked = null, position = null } = {}) {
    const copy = COPY[kind];
    const guest = !isSignedIn();
    s.session++;
    s.kind = kind;
    s.linked = linked;
    s.photos = [];
    el.form.reset();
    el.dialog.dataset.kind = kind;
    el.title.textContent = linked ? `Add details about ${linked.name}` : copy.title;
    el.lead.textContent = linked
      ? `Photos and a description help neighbors recognize ${linked.name}.`
      : copy.lead;
    el.whereLabel.textContent = copy.where;
    el.whenLabel.textContent = copy.when;
    el.description.placeholder = copy.description;
    el.nameLabel.textContent = kind === "lost" ? "Your dog's name" : "Name on its tag (optional)";
    el.name.required = kind === "lost";
    el.name.value = linked?.name.slice(0, 80) ?? "";
    el.collar.value = linked ? "yes" : "unknown";
    el.custodyField.hidden = kind !== "found";
    el.contactLabel.textContent = guest ? "Phone or email" : "Phone or email (optional)";
    el.contact.required = guest;
    el.signIn.hidden = !(guest && kind === "lost");
    el.when.max = fmt.toLocalInputValue(Date.now());
    el.when.value = el.when.max;
    setError(null);
    setBusy(false);
    renderPhotos();
    el.dialog.showModal();
    // The map can only measure its container once the dialog is open.
    ensureMap();
    map.invalidateSize({ animate: false });
    const start = initialView();
    if (start) map.setView(start.center, start.zoom, { animate: false });
    setPosition(position, { center: true });
    el.form.scrollTop = 0;
    el.title.focus({ preventScroll: true });
  }

  /** The request body, or an Error that says what is missing. */
  function payload() {
    const text = (input) => input.value.trim() || null;
    const observed = Date.parse(el.when.value);
    const missing = (message, input) => Object.assign(new Error(message), { input });

    if (!s.position) throw missing("Drop a pin on the map first.", el.map);
    if (!Number.isFinite(observed)) throw missing("Choose a date and time.", el.when);
    if (observed > Date.now() + 60_000) throw missing("The date and time cannot be in the future.", el.when);
    if (s.kind === "lost" && !text(el.name)) throw missing("Enter your dog's name.", el.name);
    if (!el.size.value) throw missing("Choose a size.", el.size);
    if (!text(el.colors)) throw missing("Describe its colors.", el.colors);
    if (!text(el.description)) throw missing("Add a short description.", el.description);
    if (!isSignedIn() && !text(el.contact)) throw missing("Leave a phone number or an email.", el.contact);

    return {
      kind: s.kind,
      linked_device_id: s.linked?.id ?? null,
      pet_name: text(el.name),
      size: el.size.value,
      colors: text(el.colors),
      breed: text(el.breed),
      has_collar: el.collar.value,
      custody_state: s.kind === "found" ? el.custody.value || null : null,
      description: text(el.description),
      latitude: s.position.latitude,
      longitude: s.position.longitude,
      location_note: text(el.note),
      observed_at: new Date(observed).toISOString(),
      contact_name: text(el.contactName),
      contact_info: text(el.contact),
      photos: s.photos.map(({ content_type, data_base64 }) => ({ content_type, data_base64 })),
    };
  }

  el.form.addEventListener("submit", async (event) => {
    event.preventDefault();
    if (s.busy) return;
    let body;
    try {
      body = payload();
    } catch (error) {
      setError(error.message);
      error.input?.focus();
      return;
    }
    const session = s.session;
    setError(null);
    setBusy(true);
    try {
      const created = await api.createReport(body);
      if (session === s.session) el.dialog.close();
      // Even if the dialog is gone: the manage link exists only in this answer.
      onCreated(created);
    } catch (error) {
      if (session !== s.session) return;
      setBusy(false);
      setError(describeWriteError(error));
    }
  });

  el.dialog.addEventListener("close", () => {
    s.session++;
    s.photos = [];
    renderPhotos();
  });

  return { open };
}

// Manage links ---------------------------------------------------------------------------
//
// A visitor's report is managed with a secret token, which the server returns
// once. The link that carries it is shown once, and kept in this browser so
// the report can be marked as reunited from here later.

const TOKENS_KEY = "internet-of-dogs:report-tokens";
const TOKEN_PATTERN = /^crt_[A-Za-z0-9_-]{43}$/;

function readTokens() {
  try {
    const stored = JSON.parse(localStorage.getItem(TOKENS_KEY) ?? "{}");
    return stored && typeof stored === "object" && !Array.isArray(stored) ? stored : {};
  } catch {
    return {};
  }
}

/** The management token of a report posted (or managed) from this browser, or null. */
export function managementToken(reportId) {
  const tokens = readTokens();
  const token = Object.hasOwn(tokens, reportId) ? tokens[reportId] : null;
  return typeof token === "string" && TOKEN_PATTERN.test(token) ? token : null;
}

/** Remember a token. Returns false when this browser does not keep it. */
export function rememberToken(reportId, token) {
  if (typeof token !== "string" || !TOKEN_PATTERN.test(token)) return false;
  try {
    localStorage.setItem(TOKENS_KEY, JSON.stringify({ ...readTokens(), [reportId]: token }));
    return true;
  } catch {
    return false;
  }
}

export function forgetToken(reportId) {
  const { [reportId]: _removed, ...rest } = readTokens();
  try {
    localStorage.setItem(TOKENS_KEY, JSON.stringify(rest));
  } catch {
    // Nothing was kept in the first place.
  }
}

/** The public link of a report. */
export function reportLink(reportId, token = null) {
  const url = new URL("/app", location.origin);
  url.searchParams.set("report", reportId);
  if (token) url.searchParams.set("token", token);
  return url.href;
}

/** The dialog that shows a new report's manage link. `show()` resolves when it is closed. */
export function createManageDialog() {
  const dialog = document.getElementById("manage-dialog");
  const link = document.getElementById("manage-link");
  const copy = document.getElementById("manage-copy");
  const note = document.getElementById("manage-note");

  copy.addEventListener("click", async () => {
    link.select();
    copy.textContent = (await copyText(link.value)) ? "Copied" : "Press Ctrl+C / Cmd+C";
  });

  return {
    show(reportId, token, { remembered }) {
      link.value = reportLink(reportId, token);
      copy.textContent = "Copy link";
      note.textContent = remembered
        ? "It is also saved in this browser, so you can manage your report from here."
        : "This browser does not save it: keep a copy somewhere safe.";
      return new Promise((resolve) => {
        dialog.addEventListener(
          "close",
          () => {
            link.value = "";
            resolve();
          },
          { once: true },
        );
        dialog.showModal();
        copy.focus();
      });
    },
  };
}
