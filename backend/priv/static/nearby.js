// The browser's own position, used to tell which pets are close by.
//
// Strictly opt-in: nothing here runs, and the browser never asks for
// permission, until `enable()` is called from a click. The choice is not
// remembered across page loads. The position stays in this module and its
// callers: it is never sent to the server or stored.

const WATCH_OPTIONS = { enableHighAccuracy: true, maximumAge: 10_000, timeout: 20_000 };
const PERMISSION_DENIED = 1;

/**
 * @param {object} options
 * @param {() => void} options.onChange Called after `status` or `position` changes.
 */
export function createNearby({ onChange }) {
  const geolocation = navigator.geolocation ?? null;
  const s = {
    /**
     * "unsupported" | "off" | "requesting" | "active" | "denied" |
     * "unavailable" (allowed, but no position yet: still watching)
     */
    status: geolocation ? "off" : "unsupported",
    /** { latitude, longitude, accuracy_m } while active, else null. */
    position: null,
    watchId: null,
  };

  function stopWatching() {
    if (s.watchId !== null) geolocation.clearWatch(s.watchId);
    s.watchId = null;
    s.position = null;
  }

  /** Ask for the position and keep following it. Call from a user gesture. */
  function enable() {
    if (!geolocation || s.watchId !== null) return;
    s.status = "requesting";
    // A late callback of a watch that was cleared meanwhile must not revive it.
    const isCurrent = () => s.watchId === watchId;
    const watchId = geolocation.watchPosition(
      ({ coords }) => {
        if (!isCurrent()) return;
        s.position = { latitude: coords.latitude, longitude: coords.longitude, accuracy_m: coords.accuracy };
        s.status = "active";
        onChange();
      },
      (error) => {
        if (!isCurrent()) return;
        if (error.code === PERMISSION_DENIED) {
          stopWatching();
          s.status = "denied";
        } else if (!s.position) {
          s.status = "unavailable";
        } else {
          return;
        }
        onChange();
      },
      WATCH_OPTIONS,
    );
    s.watchId = watchId;
    onChange();
  }

  /** Stop following the position and forget it. */
  function disable() {
    if (!geolocation) return;
    stopWatching();
    s.status = "off";
    onChange();
  }

  return {
    enable,
    disable,
    get status() {
      return s.status;
    },
    get position() {
      return s.position;
    },
  };
}
