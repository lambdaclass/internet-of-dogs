// History explorer: load a time range for one device, summarize the route and
// replay the walk with a play/pause button, speed selector and scrubber.
//
// Playback steps through fixes rather than wall-clock time, so long gaps
// (the collar asleep, the pet indoors) do not stall the replay. At 1x the
// whole route takes about PLAYBACK_SECONDS_AT_1X seconds.

import { h, icon } from "./dom.js";
import * as fmt from "./format.js";

export const HISTORY_LIMIT = 5000;
const PRESETS = {
  "1h": 60 * 60 * 1000,
  "6h": 6 * 60 * 60 * 1000,
  "24h": 24 * 60 * 60 * 1000,
  "7d": 7 * 24 * 60 * 60 * 1000,
};
const DEFAULT_PRESET = "6h";
const PLAYBACK_SECONDS_AT_1X = 60;
const MIN_POINTS_PER_SECOND = 1;
/** Ignore frame gaps longer than this (e.g. a background tab) to avoid jumps. */
const MAX_FRAME_SECONDS = 0.25;

const validPoint = (point) =>
  point &&
  fmt.isFiniteNumber(point.latitude) &&
  fmt.isFiniteNumber(point.longitude) &&
  Number.isFinite(fmt.timeOf(point.recorded_at));

/**
 * @param {object} options
 * @param {L.Map} options.map
 * @param {object} options.api REST client (needs `history`).
 * @param {object} options.elements DOM nodes of the history card and playback bar.
 * @param {() => void} options.onClose Called when the user closes the card.
 * @param {() => boolean} options.isCompact True on the mobile layout.
 */
export function createHistory({ map, api, elements: el, onClose, isCompact }) {
  const s = {
    active: false,
    view: null,
    points: [],
    latlngs: [],
    preset: DEFAULT_PRESET,
    fromMs: 0,
    toMs: 0,
    requestId: 0,
    layers: null,
    progress: null,
    marker: null,
    halo: null,
    pos: 0,
    lastIndex: -1,
    playing: false,
    speed: 1,
    raf: 0,
    lastFrame: 0,
    /** The route arrived while the map was hidden: frame it once it shows. */
    fitPending: false,
  };

  // Range ------------------------------------------------------------------------

  function applyPreset(key) {
    s.preset = key;
    s.toMs = Date.now();
    s.fromMs = s.toMs - PRESETS[key];
    el.from.value = fmt.toLocalInputValue(s.fromMs);
    el.to.value = fmt.toLocalInputValue(s.toMs);
    renderPresets();
  }

  function renderPresets() {
    for (const button of el.presets) {
      button.setAttribute("aria-pressed", String(button.dataset.range === s.preset));
    }
  }

  /** Read the custom inputs. The "to" minute is inclusive. */
  function readCustomRange() {
    const from = new Date(el.from.value).getTime();
    const to = new Date(el.to.value).getTime();
    if (!Number.isFinite(from) || !Number.isFinite(to)) {
      return { error: "Pick both a start and an end time." };
    }
    if (from > to) return { error: "The start time must be before the end time." };
    return { from, to: to + 59_999 };
  }

  // Loading ----------------------------------------------------------------------

  function setNote(message, tone = "info") {
    el.note.textContent = message ?? "";
    el.note.hidden = !message;
    el.note.dataset.tone = tone;
  }

  function setLoading(loading) {
    el.card.classList.toggle("is-loading", loading);
    el.card.setAttribute("aria-busy", String(loading));
    el.load.disabled = loading;
    el.load.textContent = loading ? "Loading..." : "Load";
  }

  async function load() {
    if (!s.active || !s.view) return;
    const requestId = ++s.requestId;
    const view = s.view;
    pause();
    setLoading(true);
    setNote(null);
    try {
      const data = await api.history(view.device.id, {
        from: new Date(s.fromMs).toISOString(),
        to: new Date(s.toMs).toISOString(),
        limit: HISTORY_LIMIT,
      });
      if (requestId !== s.requestId || !s.active) return;
      const points = (Array.isArray(data?.points) ? data.points : [])
        .filter(validPoint)
        .sort((a, b) => fmt.timeOf(a.recorded_at) - fmt.timeOf(b.recorded_at));
      setRoute(view, points);
      if (points.length >= HISTORY_LIMIT) {
        setNote(
          `Showing the first ${HISTORY_LIMIT.toLocaleString("en-US")} fixes of this range. Narrow it to see later ones.`,
          "warning",
        );
      } else if (points.length === 0) {
        setNote("No fixes recorded in this time range. Try a wider range.", "info");
      }
    } catch (error) {
      if (requestId !== s.requestId || !s.active) return;
      setRoute(view, []);
      setNote(`Could not load history: ${error.message}`, "error");
    } finally {
      if (requestId === s.requestId) setLoading(false);
    }
  }

  // Route --------------------------------------------------------------------------

  function clearLayers() {
    s.layers?.remove();
    s.layers = null;
    s.progress = null;
    s.marker = null;
    s.halo = null;
  }

  function renderStats(stats) {
    el.statPoints.textContent = stats.count.toLocaleString("en-US");
    el.statDistance.textContent = stats.count > 1 ? fmt.formatDistance(stats.distance_m) : "—";
    el.statDuration.textContent = stats.count > 1 ? fmt.formatDuration(stats.duration_ms) : "—";
    el.statAvg.textContent = fmt.formatKmh(stats.avg_mps);
    el.statMax.textContent = fmt.formatKmh(stats.max_mps);
  }

  function endpointTooltip(label, point) {
    return h(
      "div",
      { className: "route-tooltip" },
      h("strong", {}, label),
      h("span", {}, fmt.formatTime(point.recorded_at)),
    );
  }

  function setRoute(view, points) {
    pause();
    clearLayers();
    s.points = points;
    s.latlngs = points.map((point) => L.latLng(point.latitude, point.longitude));
    s.pos = 0;
    // Index 0 counts as already shown, so the first render does not pan away
    // from the route that fitRoute() is about to frame.
    s.lastIndex = 0;
    renderStats(fmt.routeStats(points));

    if (points.length === 0) {
      el.playback.hidden = true;
      return;
    }

    const color = view.color;
    const layers = L.layerGroup().addTo(map);
    s.layers = layers;
    L.polyline(s.latlngs, {
      pane: "history",
      color: "#ffffff",
      weight: 9,
      opacity: 0.9,
      interactive: false,
    }).addTo(layers);
    L.polyline(s.latlngs, { pane: "history", color, weight: 5, opacity: 0.35, interactive: false }).addTo(layers);
    s.progress = L.polyline([], { pane: "history", color, weight: 5, opacity: 1, interactive: false }).addTo(layers);

    const first = points[0];
    const last = points[points.length - 1];
    L.circleMarker(s.latlngs[0], {
      pane: "playback",
      radius: 6,
      color: "#ffffff",
      weight: 2,
      fillColor: "#16a34a",
      fillOpacity: 1,
    })
      .bindTooltip(endpointTooltip("Start", first), { direction: "top", offset: [0, -6] })
      .addTo(layers);
    if (points.length > 1) {
      L.circleMarker(s.latlngs[s.latlngs.length - 1], {
        pane: "playback",
        radius: 6,
        color: "#ffffff",
        weight: 2,
        fillColor: "#0f172a",
        fillOpacity: 1,
      })
        .bindTooltip(endpointTooltip("End", last), { direction: "top", offset: [0, -6] })
        .addTo(layers);
    }

    s.halo = L.circleMarker(s.latlngs[0], {
      pane: "playback",
      radius: 18,
      className: "playback-halo",
      stroke: false,
      fillColor: color,
      fillOpacity: 0.3,
      interactive: false,
    }).addTo(layers);
    s.marker = L.circleMarker(s.latlngs[0], {
      pane: "playback",
      radius: 9,
      color: "#ffffff",
      weight: 3,
      fillColor: color,
      fillOpacity: 1,
      interactive: false,
    }).addTo(layers);

    el.scrubber.max = String(points.length - 1);
    el.scrubber.value = "0";
    el.scrubber.disabled = points.length < 2;
    el.playback.hidden = false;

    fitRoute();
    renderPosition();
    renderPlayButton();
  }

  /** Fit the route, keeping it clear of the floating card and playback bar. */
  function fitRoute() {
    s.fitPending = false;
    if (s.latlngs.length === 0) return;
    if (map.getContainer().clientWidth === 0) {
      s.fitPending = true;
      return;
    }
    const bounds = L.latLngBounds(s.latlngs);
    const compact = isCompact();
    const wide = map.getSize().x > 760;
    map.fitBounds(bounds, {
      paddingTopLeft: compact ? [30, 260] : [50, 80],
      paddingBottomRight: compact ? [30, 190] : [wide ? 360 : 50, 170],
      maxZoom: 17,
    });
  }

  // Playback -------------------------------------------------------------------------

  function renderPosition() {
    const n = s.points.length;
    if (n === 0 || !s.marker) return;
    s.pos = Math.min(Math.max(s.pos, 0), n - 1);
    const index = Math.floor(s.pos);
    const fraction = s.pos - index;
    const a = s.latlngs[index];
    const b = s.latlngs[Math.min(index + 1, n - 1)];
    const latlng = L.latLng(a.lat + (b.lat - a.lat) * fraction, a.lng + (b.lng - a.lng) * fraction);

    s.marker.setLatLng(latlng);
    s.halo.setLatLng(latlng);
    const traveled = s.latlngs.slice(0, index + 1);
    if (fraction > 0) traveled.push(latlng);
    s.progress.setLatLngs(traveled);

    const nearest = Math.round(s.pos);
    const point = s.points[nearest];
    el.time.textContent = fmt.formatTime(point.recorded_at);
    el.coords.textContent = fmt.formatCoordinates(point);
    el.speed.textContent = fmt.formatKmh(point.speed_mps);
    el.battery.textContent = fmt.formatBattery(point);
    el.index.textContent = `${(nearest + 1).toLocaleString("en-US")} / ${n.toLocaleString("en-US")}`;
    el.scrubber.value = String(nearest);
    el.scrubber.style.setProperty("--fill", `${n > 1 ? (s.pos / (n - 1)) * 100 : 100}%`);

    // Keep the marker on screen while playing or scrubbing.
    if (index !== s.lastIndex) {
      s.lastIndex = index;
      if (!map.getBounds().pad(-0.15).contains(latlng)) map.panTo(latlng, { animate: true, duration: 0.4 });
    }
  }

  function renderPlayButton() {
    const label = s.playing ? "Pause" : "Play";
    el.play.replaceChildren(icon(s.playing ? "pause" : "play", { size: 18 }));
    el.play.setAttribute("aria-label", label);
    el.play.title = label;
    el.play.disabled = s.points.length < 2;
    el.playback.classList.toggle("is-playing", s.playing);
  }

  function renderSpeed() {
    for (const button of el.speeds) {
      button.setAttribute("aria-pressed", String(Number(button.dataset.speed) === s.speed));
    }
  }

  const pointsPerSecond = () =>
    Math.max(MIN_POINTS_PER_SECOND, (s.points.length - 1) / PLAYBACK_SECONDS_AT_1X);

  function tick(timestamp) {
    if (!s.playing) return;
    const n = s.points.length;
    if (s.lastFrame) {
      const elapsed = Math.min((timestamp - s.lastFrame) / 1000, MAX_FRAME_SECONDS);
      s.pos = Math.min(n - 1, s.pos + elapsed * pointsPerSecond() * s.speed);
    }
    s.lastFrame = timestamp;
    renderPosition();
    if (s.pos >= n - 1) {
      pause();
      return;
    }
    s.raf = requestAnimationFrame(tick);
  }

  function play() {
    const n = s.points.length;
    if (n < 2 || s.playing) return;
    if (s.pos >= n - 1) s.pos = 0;
    s.playing = true;
    s.lastFrame = 0;
    renderPlayButton();
    s.raf = requestAnimationFrame(tick);
  }

  function pause() {
    if (s.raf) cancelAnimationFrame(s.raf);
    s.raf = 0;
    if (!s.playing) return;
    s.playing = false;
    renderPlayButton();
  }

  // Public API -------------------------------------------------------------------------

  /** Show the history of `view`, keeping the current range selection. */
  function enter(view) {
    s.active = true;
    s.view = view;
    el.card.hidden = false;
    el.device.textContent = view.device.name;
    if (s.preset) applyPreset(s.preset);
    if (isCompact()) el.custom.open = false;
    load();
  }

  function exit() {
    s.active = false;
    s.requestId++;
    pause();
    clearLayers();
    s.view = null;
    s.points = [];
    s.latlngs = [];
    setLoading(false);
    setNote(null);
    el.card.hidden = true;
    el.playback.hidden = true;
  }

  // Wiring -------------------------------------------------------------------------------

  for (const button of el.presets) {
    button.addEventListener("click", () => {
      applyPreset(button.dataset.range);
      load();
    });
  }
  for (const input of [el.from, el.to]) {
    input.addEventListener("input", () => {
      s.preset = null;
      renderPresets();
    });
  }
  el.form.addEventListener("submit", (event) => {
    event.preventDefault();
    if (s.preset) {
      applyPreset(s.preset);
    } else {
      const range = readCustomRange();
      if (range.error) {
        setNote(range.error, "error");
        return;
      }
      s.fromMs = range.from;
      s.toMs = range.to;
    }
    load();
  });
  el.close.addEventListener("click", () => onClose());
  el.play.addEventListener("click", () => (s.playing ? pause() : play()));
  for (const button of el.speeds) {
    button.addEventListener("click", () => {
      s.speed = Number(button.dataset.speed) || 1;
      renderSpeed();
    });
  }
  el.scrubber.addEventListener("input", () => {
    pause();
    s.pos = Number(el.scrubber.value) || 0;
    renderPosition();
  });

  renderPresets();
  renderSpeed();
  renderPlayButton();

  return {
    enter,
    exit,
    pause,
    /** The map became visible again: frame a route that loaded meanwhile. */
    onMapShown() {
      if (s.active && s.fitPending) fitRoute();
    },
    isActive: () => s.active,
    get deviceId() {
      return s.view?.device.id ?? null;
    },
  };
}
