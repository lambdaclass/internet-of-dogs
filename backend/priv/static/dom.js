// DOM helpers: element creation, inline SVG icons and clipboard access.
//
// Security: `h` turns every non-node child into a text node and every prop
// into an attribute or listener, so API strings can never be parsed as HTML.
// Icons are built with `createElementNS` from the static path table below.

const SVG_NS = "http://www.w3.org/2000/svg";

/**
 * Create an element. Children that are not nodes become text nodes, so API
 * strings are never parsed as HTML.
 */
export function h(tag, props = {}, ...children) {
  const node = document.createElement(tag);
  for (const [key, value] of Object.entries(props ?? {})) {
    if (value === null || value === undefined || value === false) continue;
    if (key === "className") node.className = value;
    else if (key === "style") Object.assign(node.style, value);
    else if (key.startsWith("on") && typeof value === "function") {
      node.addEventListener(key.slice(2), value);
    } else node.setAttribute(key, value === true ? "" : String(value));
  }
  for (const child of children.flat()) {
    if (child === null || child === undefined || child === false) continue;
    node.append(child instanceof Node ? child : String(child));
  }
  return node;
}

// Simple 24x24 stroke icons, drawn for this app.
const SHIELD = "M12 3l7.5 3v5.5c0 4.6-3.2 8.2-7.5 9.5-4.3-1.3-7.5-4.9-7.5-9.5V6z";
const BELL = ["M6 16.5V11a6 6 0 0 1 12 0v5.5l1.5 1.5h-15z", "M10 20.5a2 2 0 0 0 4 0"];
const BATTERY = ["M4 8h13a1 1 0 0 1 1 1v6a1 1 0 0 1-1 1H4a1 1 0 0 1-1-1V9a1 1 0 0 1 1-1z", "M21 11v2"];
const RING = "M8 12a4 4 0 1 0 8 0a4 4 0 1 0-8 0";
const STAR = "M12 3.5l2.6 5.4 5.9.8-4.3 4.1 1 5.9-5.2-2.8-5.2 2.8 1-5.9-4.3-4.1 5.9-.8z";

const ICONS = {
  plus: ["M12 5v14", "M5 12h14"],
  x: ["M6 6l12 12", "M18 6L6 18"],
  check: ["M5 12.5l4.5 4.5L19 7"],
  trash: ["M4 7h16", "M9 7V4.5h6V7", "M6.5 7l1 13h9l1-13", "M10 11v5.5", "M14 11v5.5"],
  pencil: ["M4 20h4L19.5 8.5a2.1 2.1 0 0 0-3-3L5 17v3z", "M14.5 7.5l3 3"],
  pause: ["M9 5v14", "M15 5v14"],
  play: ["M7.5 4.8v14.4L19 12z"],
  focus: ["M12 2.5v4", "M12 17.5v4", "M2.5 12h4", "M17.5 12h4", RING],
  bell: BELL,
  bellOff: [...BELL, "M3 3l18 18"],
  copy: ["M9 9h11v11H9z", "M5 15H4V4h11v1"],
  rotate: ["M20 12a8 8 0 1 1-2.34-5.66", "M20 4v5h-5"],
  menu: ["M4 7h16", "M4 12h16", "M4 17h16"],
  map: ["M9 4L3 6.5V20l6-2.5 6 2.5 6-2.5V4l-6 2.5z", "M9 4v13.5", "M15 6.5V20"],
  history: ["M3.5 12a8.5 8.5 0 1 0 2.5-6", "M3.5 4v4h4", "M12 8v4l3 2"],
  eye: ["M2.5 12C5 7.5 8.3 5.5 12 5.5s7 2 9.5 6.5c-2.5 4.5-5.8 6.5-9.5 6.5s-7-2-9.5-6.5z", "M9.5 12a2.5 2.5 0 1 0 5 0a2.5 2.5 0 1 0-5 0"],
  pin: [
    "M12 21s-6.5-6-6.5-11a6.5 6.5 0 0 1 13 0c0 5-6.5 11-6.5 11z",
    "M9.5 10a2.5 2.5 0 1 0 5 0a2.5 2.5 0 1 0-5 0",
  ],
  shield: [SHIELD],
  shieldCheck: [SHIELD, "M9 12l2 2 4-4"],
  shieldX: [SHIELD, "M9.5 9.5l5 5", "M14.5 9.5l-5 5"],
  batteryLow: [...BATTERY, "M6 11v2"],
  batteryAlert: [...BATTERY, "M10.5 10v2", "M10.5 14.5v.01"],
  radio: [
    "M12 12h.01",
    "M8.5 8.5a5 5 0 0 0 0 7",
    "M15.5 8.5a5 5 0 0 1 0 7",
    "M5.6 5.6a9 9 0 0 0 0 12.8",
    "M18.4 5.6a9 9 0 0 1 0 12.8",
  ],
  dice: ["M4.5 4.5h15v15h-15z", "M9 9h.01", "M15 15h.01", "M15 9h.01", "M9 15h.01", "M12 12h.01"],
  leaf: ["M5 19c0-8 5-13 14-14 0 9-5 14-13 14", "M5 19l7-7"],
  gauge: ["M4 17a8 8 0 1 1 16 0", "M12 17l4-5"],
  info: ["M3 12a9 9 0 1 0 18 0a9 9 0 1 0-18 0", "M12 11v5", "M12 8h.01"],
  key: ["M5 15a4 4 0 1 0 8 0a4 4 0 1 0-8 0", "M12 12l8-8", "M17 7l2 2", "M15 9l1.5 1.5"],
  paw: [
    "M7.5 9.5a1.75 2.25 0 1 0 3.5 0a1.75 2.25 0 1 0-3.5 0",
    "M13 9.5a1.75 2.25 0 1 0 3.5 0a1.75 2.25 0 1 0-3.5 0",
    "M3.75 13a1.6 2 0 1 0 3.2 0a1.6 2 0 1 0-3.2 0",
    "M17.05 13a1.6 2 0 1 0 3.2 0a1.6 2 0 1 0-3.2 0",
    "M12 13.5c-2.4 0-4.5 2.6-4.5 4.4 0 1.3 1 2.1 2.3 2.1.8 0 1.4-.4 2.2-.4s1.4.4 2.2.4c1.3 0 2.3-.8 2.3-2.1 0-1.8-2.1-4.4-4.5-4.4z",
  ],
  users: [
    "M4 20v-1a5 5 0 0 1 10 0v1",
    "M5.5 8.5a3.5 3.5 0 1 0 7 0a3.5 3.5 0 1 0-7 0",
    "M16 4.3a3.5 3.5 0 0 1 0 8.4",
    "M17.5 14.6A5 5 0 0 1 20 19v1",
  ],
  lock: ["M5.5 11h13v9.5h-13z", "M8.5 11V7.5a3.5 3.5 0 0 1 7 0V11"],
  siren: ["M12 3.5L2.5 20h19z", "M12 10v4.5", "M12 17.5v.01"],
  logout: ["M14 4.5h4.5v15H14", "M10 16.5L5.5 12 10 7.5", "M5.5 12H15"],
  search: ["M4 11a7 7 0 1 0 14 0a7 7 0 1 0-14 0", "M20 20l-4-4"],
  chevronLeft: ["M15 18l-6-6 6-6"],
  chevronRight: ["M9 18l6-6-6-6"],
  arrowLeft: ["M19 12H5", "M11 6l-6 6 6 6"],
  send: ["M21 3L10 14", "M21 3l-6.5 18-3.5-7-7-3.5z"],
  list: ["M9 6h11", "M9 12h11", "M9 18h11", "M4 6h.01", "M4 12h.01", "M4 18h.01"],
  star: [STAR],
  starFilled: [STAR],
  volume: ["M4 9.5v5h3.5L12 18.5v-13L7.5 9.5z", "M15.5 9a4.2 4.2 0 0 1 0 6", "M18.3 6.2a8.2 8.2 0 0 1 0 11.6"],
  locate: [
    "M5.5 12a6.5 6.5 0 1 0 13 0a6.5 6.5 0 1 0-13 0",
    "M12 2.5v3",
    "M12 18.5v3",
    "M2.5 12h3",
    "M18.5 12h3",
    "M12 12h.01",
  ],
  battery: BATTERY,
  sliders: ["M4 8h9", "M17 8h3", "M13 8a2 2 0 1 0 4 0a2 2 0 1 0-4 0", "M4 16h3", "M11 16h9", "M7 16a2 2 0 1 0 4 0a2 2 0 1 0-4 0"],
  home: ["M4 11l8-7 8 7", "M6 9.5V20h12V9.5", "M10 20v-5.5h4V20"],
};

const FILLED = new Set(["play", "starFilled"]);
/** Filled without an outline, so small shapes keep their gaps. */
const SOLID = new Set(["paw"]);

/** An inline SVG icon (decorative: hidden from assistive technology). */
export function icon(name, { size = 16, className = "" } = {}) {
  const svg = document.createElementNS(SVG_NS, "svg");
  svg.setAttribute("viewBox", "0 0 24 24");
  svg.setAttribute("width", String(size));
  svg.setAttribute("height", String(size));
  svg.setAttribute("fill", "none");
  svg.setAttribute("stroke", "currentColor");
  svg.setAttribute("stroke-width", "2");
  svg.setAttribute("stroke-linecap", "round");
  svg.setAttribute("stroke-linejoin", "round");
  svg.setAttribute("aria-hidden", "true");
  svg.setAttribute("focusable", "false");
  svg.setAttribute("class", `icon ${className}`.trim());
  if (SOLID.has(name)) {
    svg.setAttribute("fill", "currentColor");
    svg.setAttribute("stroke", "none");
  }
  for (const d of ICONS[name] ?? ICONS.info) {
    const path = document.createElementNS(SVG_NS, "path");
    path.setAttribute("d", d);
    if (FILLED.has(name)) path.setAttribute("fill", "currentColor");
    svg.append(path);
  }
  return svg;
}

// Sign-in provider marks, drawn to each brand's guidelines: Google's
// four-colour "G" (on a white button) and the Apple logo (in the button's
// text colour, white on black). Static path data, never markup.
const BRAND_ICONS = {
  google: {
    viewBox: "0 0 48 48",
    paths: [
      [
        "#EA4335",
        "M24 9.5c3.54 0 6.71 1.22 9.21 3.6l6.85-6.85C35.9 2.38 30.47 0 24 0 14.62 0 6.51 5.38 2.56 13.22l7.98 6.19C12.43 13.72 17.74 9.5 24 9.5z",
      ],
      [
        "#4285F4",
        "M46.98 24.55c0-1.57-.15-3.09-.38-4.55H24v9.02h12.94c-.58 2.96-2.26 5.48-4.78 7.18l7.73 6c4.51-4.18 7.09-10.36 7.09-17.65z",
      ],
      [
        "#FBBC05",
        "M10.53 28.59c-.48-1.45-.76-2.99-.76-4.59s.27-3.14.76-4.59l-7.98-6.19C.92 16.46 0 20.12 0 24c0 3.88.92 7.54 2.56 10.78l7.97-6.19z",
      ],
      [
        "#34A853",
        "M24 48c6.48 0 11.93-2.13 15.89-5.81l-7.73-6c-2.15 1.45-4.92 2.3-8.16 2.3-6.26 0-11.57-4.22-13.47-9.91l-7.98 6.19C6.51 42.62 14.62 48 24 48z",
      ],
    ],
  },
  apple: {
    viewBox: "0 0 24 24",
    paths: [
      [
        "currentColor",
        "M12.152 6.896c-.948 0-2.415-1.078-3.96-1.04-2.04.027-3.91 1.183-4.961 3.014-2.117 3.675-.546 9.103 1.519 12.09 1.013 1.454 2.208 3.09 3.792 3.039 1.52-.065 2.09-.987 3.935-.987 1.831 0 2.35.987 3.96.948 1.637-.026 2.676-1.48 3.676-2.948 1.156-1.688 1.636-3.325 1.662-3.415-.039-.013-3.182-1.221-3.22-4.857-.026-3.04 2.48-4.494 2.597-4.559-1.429-2.09-3.623-2.324-4.39-2.376-2-.156-3.675 1.09-4.61 1.09zM15.53 3.83c.843-1.012 1.4-2.427 1.245-3.83-1.207.052-2.662.805-3.532 1.818-.78.896-1.454 2.338-1.273 3.714 1.338.104 2.715-.688 3.559-1.701",
      ],
    ],
  },
};

/**
 * The mark of a sign-in provider (`"google"` or `"apple"`) as an inline SVG,
 * decorative: the button around it carries the label.
 */
export function oauthIcon(provider, { size = 18, className = "" } = {}) {
  const brand = BRAND_ICONS[provider];
  if (!brand) return icon("key", { size, className });
  const svg = document.createElementNS(SVG_NS, "svg");
  svg.setAttribute("viewBox", brand.viewBox);
  svg.setAttribute("width", String(size));
  svg.setAttribute("height", String(size));
  svg.setAttribute("aria-hidden", "true");
  svg.setAttribute("focusable", "false");
  svg.setAttribute("class", `icon oauth-icon oauth-icon--${provider} ${className}`.trim());
  for (const [fill, d] of brand.paths) {
    const path = document.createElementNS(SVG_NS, "path");
    path.setAttribute("fill", fill);
    path.setAttribute("d", d);
    svg.append(path);
  }
  return svg;
}

/** Prepend an icon to every static element that declares `data-icon`. */
export function hydrateIcons(root = document) {
  for (const element of root.querySelectorAll("[data-icon]")) {
    element.prepend(icon(element.dataset.icon, { size: Number(element.dataset.iconSize) || 16 }));
  }
}

/** Copy text to the clipboard, falling back to `execCommand` on plain HTTP. */
export async function copyText(text) {
  if (navigator.clipboard && window.isSecureContext) {
    try {
      await navigator.clipboard.writeText(text);
      return true;
    } catch {
      // Fall through to the legacy path (e.g. permission denied).
    }
  }
  // Content outside an open modal dialog is inert, so the temporary buffer
  // must live inside the dialog for `select()` to work.
  const host = document.querySelector("dialog[open]") ?? document.body;
  const buffer = h("textarea", { className: "copy-buffer", readonly: true, "aria-hidden": "true" });
  buffer.value = text;
  host.append(buffer);
  buffer.select();
  let copied = false;
  try {
    copied = document.execCommand("copy");
  } catch {
    copied = false;
  }
  buffer.remove();
  return copied;
}

/** Lowercase hex string from `bytes` cryptographically random bytes. */
export function randomHex(bytes) {
  const values = crypto.getRandomValues(new Uint8Array(bytes));
  return Array.from(values, (value) => value.toString(16).padStart(2, "0")).join("");
}
