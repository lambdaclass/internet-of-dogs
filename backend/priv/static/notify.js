// Alert notifications: browser Notification API plus a short chime generated
// with the Web Audio API (no audio files needed).
//
// Browsers only allow notification permission prompts and audio playback
// after a user gesture, so `enable()` must be called from a click handler.

const STORAGE_KEY = "internet-of-dogs:notifications";

function readPreference() {
  try {
    return localStorage.getItem(STORAGE_KEY) === "on";
  } catch {
    return false;
  }
}

function writePreference(enabled) {
  try {
    localStorage.setItem(STORAGE_KEY, enabled ? "on" : "off");
  } catch {
    // Storage can be unavailable (private mode); the toggle still works.
  }
}

let audioContext = null;

function getAudioContext() {
  const AudioContextClass = window.AudioContext || window.webkitAudioContext;
  if (!AudioContextClass) return null;
  if (!audioContext) audioContext = new AudioContextClass();
  return audioContext;
}

function unlockAudio() {
  const context = getAudioContext();
  if (context && context.state === "suspended") context.resume().catch(() => {});
}

/** A soft two-note "ding-dong". */
function chime() {
  const context = getAudioContext();
  if (!context) return;
  if (context.state === "suspended") context.resume().catch(() => {});
  const start = context.currentTime + 0.02;
  const master = context.createGain();
  master.gain.value = 0.14;
  master.connect(context.destination);
  for (const [frequency, offset] of [
    [880, 0],
    [1174.66, 0.17],
  ]) {
    const oscillator = context.createOscillator();
    const gain = context.createGain();
    oscillator.type = "sine";
    oscillator.frequency.value = frequency;
    gain.gain.setValueAtTime(0.0001, start + offset);
    gain.gain.exponentialRampToValueAtTime(1, start + offset + 0.015);
    gain.gain.exponentialRampToValueAtTime(0.0001, start + offset + 0.55);
    oscillator.connect(gain).connect(master);
    oscillator.start(start + offset);
    oscillator.stop(start + offset + 0.6);
  }
}

/**
 * Two short, soft high tones that confirm a ring request in this browser. It
 * is feedback for the button press, not the sound of the collar. Browsers
 * only play it once `unlockAudio()` ran inside a user gesture.
 */
export function ringFeedback() {
  const context = getAudioContext();
  if (!context) return;
  if (context.state === "suspended") context.resume().catch(() => {});
  const start = context.currentTime + 0.02;
  const master = context.createGain();
  master.gain.value = 0.07;
  master.connect(context.destination);
  for (const [frequency, offset] of [
    [1567.98, 0],
    [2093, 0.12],
  ]) {
    const oscillator = context.createOscillator();
    const gain = context.createGain();
    oscillator.type = "sine";
    oscillator.frequency.value = frequency;
    gain.gain.setValueAtTime(0.0001, start + offset);
    gain.gain.exponentialRampToValueAtTime(1, start + offset + 0.01);
    gain.gain.exponentialRampToValueAtTime(0.0001, start + offset + 0.1);
    oscillator.connect(gain).connect(master);
    oscillator.start(start + offset);
    oscillator.stop(start + offset + 0.12);
  }
}

export const notifications = {
  enabled: readPreference(),

  /** "granted" | "denied" | "default" | "unsupported" */
  permission() {
    return "Notification" in window ? Notification.permission : "unsupported";
  },

  /** Turn alerts on. Call from a user gesture; resolves with the permission. */
  async enable() {
    unlockAudio();
    let permission = this.permission();
    if (permission === "default") {
      try {
        permission = await Notification.requestPermission();
      } catch {
        permission = this.permission();
      }
    }
    this.enabled = true;
    writePreference(true);
    return permission;
  },

  disable() {
    this.enabled = false;
    writePreference(false);
  },

  unlockAudio,
  chime,
  ringFeedback,

  /** Chime and show a desktop notification (when permitted). */
  alert({ title, body, tag, onClick }) {
    if (!this.enabled) return;
    chime();
    if (this.permission() !== "granted") return;
    try {
      const notification = new Notification(title, { body, tag });
      notification.onclick = () => {
        window.focus();
        notification.close();
        onClick?.();
      };
    } catch {
      // Some mobile browsers only allow notifications from a service worker.
    }
  },
};
