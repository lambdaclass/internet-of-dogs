// Sign-in screen (Sign in with Google / Sign in with Apple), demo quick
// logins and the signed-in account bar, plus the OAuth helpers the admin
// console (`/admin`) shares.
//
// Signing in is a plain link to `GET /api/v1/auth/oauth/:provider/start`:
// the browser leaves for Google or Apple and comes back through the
// server's callback, which sets the HttpOnly `pt_session` cookie and
// redirects to `/app` (or `/admin`), or adds `?auth_error=<code>` when the
// sign-in failed. A first sign-in creates the account. No password and no
// session token is ever handled here.
//
// Demo accounts (listed only while the server runs with DEMO_MODE=true) are
// the `@demo.local` accounts seeded by `scripts/simulate_community.py`; one
// click is a `POST /api/v1/auth/demo-login` with the account's email only.
//
// Security: names, emails and server messages are rendered with
// `textContent` (via the `h` helper) only. The `auth_error` URL parameter is
// never rendered: it only selects one of the fixed messages below.

import { copyText, h, icon, oauthIcon } from "./dom.js";

export const DEMO_EMAIL_SUFFIX = "@demo.local";
export const DEMO_SEED_COMMAND = "python3 scripts/simulate_community.py";

const AVATAR_COLORS = ["#2563eb", "#9333ea", "#db2777", "#ea580c", "#0891b2", "#4f46e5", "#ca8a04", "#0d9488"];

// Sign in with Google / Apple ------------------------------------------------------

/** The providers this UI can render, in display order, with their names. */
const OAUTH_PROVIDERS = [
  ["google", "Google"],
  ["apple", "Apple"],
];

/** Wait before retrying a failed `GET /api/v1/auth/providers`. */
const PROVIDERS_RETRY_MS = 5000;

/**
 * What each `?auth_error=` code of the OAuth callback means to the user.
 * Only these exact codes are recognised; anything else gets
 * `GENERIC_AUTH_ERROR`.
 */
export const OAUTH_ERROR_MESSAGES = Object.freeze({
  cancelled: "Sign-in was cancelled. Choose Google or Apple to try again.",
  invalid_state: "That sign-in attempt expired or was already used. Please start again.",
  unverified_email:
    "Google or Apple did not confirm a verified email address for this account, so you were not signed in. " +
    "Verify your email with the provider, then try again.",
  provider_error: "Google or Apple could not complete the sign-in. Please try again in a moment.",
  account_conflict:
    "This email is already linked to a different Google or Apple account. " +
    "Sign in with the account you used before.",
});

export const GENERIC_AUTH_ERROR = "Sign-in failed. Please try again.";

/** The message for an `auth_error` code (never the code itself). */
export function describeAuthError(code) {
  return typeof code === "string" && Object.prototype.hasOwnProperty.call(OAUTH_ERROR_MESSAGES, code)
    ? OAUTH_ERROR_MESSAGES[code]
    : GENERIC_AUTH_ERROR;
}

/**
 * Take the `auth_error` parameter the OAuth callback added to this page's
 * URL: remove it from the address bar (keeping any other parameters and the
 * hash), and return its message, or null when there was none.
 */
export function consumeAuthError() {
  let url;
  try {
    url = new URL(window.location.href);
  } catch {
    return null;
  }
  if (!url.searchParams.has("auth_error")) return null;
  const code = url.searchParams.get("auth_error");
  url.searchParams.delete("auth_error");
  const query = url.searchParams.toString();
  try {
    window.history.replaceState(null, "", `${url.pathname}${query ? `?${query}` : ""}${url.hash}`);
  } catch {
    // The message still shows; only the address bar keeps the parameter.
  }
  return describeAuthError(code);
}

/** Where a sign-in with `provider` starts; the server allows `/app` and `/admin`. */
function oauthStartUrl(provider, returnTo) {
  return `/api/v1/auth/oauth/${encodeURIComponent(provider)}/start?return_to=${encodeURIComponent(returnTo)}`;
}

function preventWhileBusy(event) {
  if (event.currentTarget.getAttribute("aria-disabled") === "true") event.preventDefault();
}

/** Mark the provider links busy (while a demo login runs) or ready again. */
export function setOAuthButtonsBusy(container, busy) {
  for (const link of container.querySelectorAll(".oauth-btn")) {
    if (busy) {
      link.setAttribute("aria-disabled", "true");
      link.tabIndex = -1;
    } else {
      link.removeAttribute("aria-disabled");
      link.removeAttribute("tabindex");
    }
  }
}

/**
 * Render "Continue with Google" / "Continue with Apple" links into
 * `container` for the configured `providers` (unknown names are ignored).
 * `providers: null` (not loaded yet) shows nothing; an empty list shows
 * `emptyNote`, the hint for a server without any provider configured.
 * `busy` renders the links disabled.
 */
export function renderOAuthButtons(container, emptyNote, { providers = null, returnTo = "/app", busy = false } = {}) {
  const configured = Array.isArray(providers)
    ? OAUTH_PROVIDERS.filter(([provider]) => providers.includes(provider))
    : [];
  container.replaceChildren(
    ...configured.map(([provider, name]) =>
      h(
        "a",
        {
          className: `oauth-btn oauth-btn--${provider}`,
          href: oauthStartUrl(provider, returnTo),
          "data-provider": provider,
          onclick: preventWhileBusy,
        },
        h("span", { className: "oauth-btn__icon" }, oauthIcon(provider, { size: 20 })),
        h("span", { className: "oauth-btn__label" }, `Continue with ${name}`),
      ),
    ),
  );
  setOAuthButtonsBusy(container, busy);
  container.hidden = configured.length === 0;
  if (emptyNote) emptyNote.hidden = !(Array.isArray(providers) && configured.length === 0);
}

/**
 * The provider buttons of a sign-in card: `load()` resolves with the body of
 * `GET /api/v1/auth/providers`; the latest request wins. After a failure the
 * buttons already shown stay, `onError(error)` reports it (and
 * `onError(null)` the recovery), and the request is retried every few
 * seconds, or as soon as the browser is back online, until `stop()`.
 * `onRender()` runs after every render.
 */
export function createOAuthButtons({ container, emptyNote, returnTo, load, onError, onRender }) {
  const s = { providers: null, busy: false, request: 0, timer: null, active: false, failed: false };

  function render() {
    renderOAuthButtons(container, emptyNote, { providers: s.providers, returnTo, busy: s.busy });
    onRender?.();
  }

  async function refresh() {
    clearTimeout(s.timer);
    s.timer = null;
    s.active = true;
    const request = ++s.request;
    try {
      const data = await load();
      if (request !== s.request) return;
      s.providers = Array.isArray(data?.providers) ? data.providers.filter((name) => typeof name === "string") : [];
      s.failed = false;
      onError?.(null);
    } catch (error) {
      if (request !== s.request) return;
      s.failed = true;
      onError?.(error);
      if (s.active) s.timer = setTimeout(refresh, PROVIDERS_RETRY_MS);
    }
    render();
  }

  /** Stop retrying and ignore the request in flight (the card was hidden). */
  function stop() {
    s.active = false;
    s.request++;
    clearTimeout(s.timer);
    s.timer = null;
  }

  window.addEventListener("online", () => {
    if (s.active && s.failed) refresh();
  });

  return {
    refresh,
    stop,
    setBusy(busy) {
      s.busy = busy;
      setOAuthButtonsBusy(container, busy);
    },
    /** The first provider link, to move focus into the card. */
    first: () => container.querySelector(".oauth-btn"),
  };
}

/** The banner text for a failed `GET /api/v1/auth/providers`. */
export const providersErrorMessage = (error) =>
  `Could not load the sign-in options (${error?.message ?? "unknown error"}). Retrying...`;

// Demo accounts and the account bar --------------------------------------------------

export const isDemoEmail = (email) => typeof email === "string" && email.endsWith(DEMO_EMAIL_SUFFIX);

const petCountLabel = (count) => (count === 1 ? "1 pet" : `${count} pets`);

/** Platform admins (`role: "admin"`) can open the `/admin` console. */
export const isAdmin = (account) => account?.role === "admin";

/** What a demo account is listed with: its role for an admin, else its pets. */
const demoAccountMeta = (account) => (isAdmin(account) ? "Platform admin" : petCountLabel(account.pet_count));

function validAccount(account) {
  return (
    account &&
    typeof account.email === "string" &&
    typeof account.display_name === "string" &&
    Number.isFinite(account.pet_count)
  );
}

function avatarColor(name) {
  let hash = 0;
  for (const char of String(name)) hash = (hash * 31 + char.codePointAt(0)) >>> 0;
  return AVATAR_COLORS[hash % AVATAR_COLORS.length];
}

function initial(name) {
  const first = String(name ?? "")
    .trim()
    .codePointAt(0);
  return first ? String.fromCodePoint(first).toUpperCase() : "?";
}

/**
 * @param {object} options
 * @param {object} options.api REST client.
 * @param {object} options.elements DOM nodes of the auth screen and account bar.
 * @param {() => Promise<void>} options.onAuthenticated Called after a successful
 *   demo login; rejects if the session could not be started.
 * @param {(email: string) => void} options.onSwitchUser Demo user picked in the account bar.
 * @param {() => void} options.onSignOut Sign out clicked in the account bar.
 * @param {(text: string, options?: object) => void} options.showToast
 */
export function createAuth({ api, elements: el, onAuthenticated, onSwitchUser, onSignOut, showToast }) {
  const s = {
    busy: false,
    /** Email of the demo account being signed in to, while it runs. */
    busyEmail: null,
    accountBusy: false,
    /** The message passed to `show()` (or a failed demo login). */
    message: null,
    /** Why the sign-in options could not be loaded, while that lasts. */
    providersError: null,
    /** Move focus into the card once its first control is rendered. */
    focusPending: false,
    /** null: not in demo mode (or not loaded); otherwise the listed accounts. */
    demoAccounts: null,
    demoRequest: 0,
    owner: null,
    demoMode: false,
  };

  // Auth screen ----------------------------------------------------------------

  const isShown = () => !el.screen.hidden;

  /** One banner: the sign-in message first, else a provider list failure. */
  function renderError() {
    const text = s.message ?? s.providersError;
    el.error.textContent = text ?? "";
    el.error.hidden = !text;
  }

  function setMessage(message) {
    s.message = message ?? null;
    renderError();
  }

  function focusFirstControl() {
    if (!s.focusPending || !isShown()) return;
    const target = oauth.first() ?? el.demoList.querySelector("button:not(:disabled)");
    if (!target) return;
    s.focusPending = false;
    target.focus({ preventScroll: true });
  }

  const oauth = createOAuthButtons({
    container: el.providers,
    emptyNote: el.providersEmpty,
    returnTo: "/app",
    load: () => api.providers(),
    onError: (error) => {
      s.providersError = error ? providersErrorMessage(error) : null;
      renderError();
    },
    onRender: () => focusFirstControl(),
  });

  /** Disable every sign-in control while a demo login runs. */
  function setBusy(busy) {
    s.busy = busy;
    el.screen.setAttribute("aria-busy", String(busy));
    oauth.setBusy(busy);
    renderDemo();
  }

  /**
   * Show the sign-in screen with an optional message (an OAuth callback
   * error, an ended session...). Idempotent: when it is already visible only
   * the message changes, and the sign-in options are reloaded.
   */
  function show({ message = null } = {}) {
    if (!isShown()) {
      s.busyEmail = null;
      setBusy(false);
      el.screen.hidden = false;
      s.focusPending = true;
    }
    setMessage(message);
    oauth.refresh();
    loadDemoAccounts();
  }

  function hide() {
    el.screen.hidden = true;
    s.focusPending = false;
    s.providersError = null;
    setMessage(null);
    oauth.stop();
  }

  async function authenticate(action, { describeError, busyEmail = null }) {
    if (s.busy) return;
    setMessage(null);
    s.busyEmail = busyEmail;
    setBusy(true);
    try {
      await action();
      await onAuthenticated();
    } catch (error) {
      setMessage(describeError(error));
    } finally {
      s.busyEmail = null;
      setBusy(false);
    }
  }

  // Demo accounts ----------------------------------------------------------------

  /** Fetch the demo account list; resolves with it, or null outside demo mode. */
  async function loadDemoAccounts() {
    const request = ++s.demoRequest;
    let accounts = null;
    try {
      const data = await api.demoAccounts();
      if (data?.demo_mode === true && Array.isArray(data.accounts)) accounts = data.accounts.filter(validAccount);
    } catch {
      // 404 outside demo mode, or the server is unreachable: no demo section.
      accounts = null;
    }
    if (request !== s.demoRequest) return s.demoAccounts;
    s.demoAccounts = accounts;
    renderDemo();
    renderSwitcher();
    focusFirstControl();
    return accounts;
  }

  function renderDemo() {
    const accounts = s.demoAccounts;
    el.demo.hidden = accounts === null;
    if (accounts === null) {
      el.demoList.replaceChildren();
      return;
    }
    el.demoEmpty.hidden = accounts.length > 0;
    el.demoList.hidden = accounts.length === 0;
    // Platform admins first, on a row of their own, so they stand out.
    const ordered = [...accounts.filter(isAdmin), ...accounts.filter((account) => !isAdmin(account))];
    el.demoList.replaceChildren(
      ...ordered.map((account) => {
        const signingIn = s.busyEmail === account.email;
        return h(
          "button",
          {
            type: "button",
            className: isAdmin(account) ? "demo-account demo-account--admin" : "demo-account",
            disabled: s.busy,
            "aria-busy": signingIn ? "true" : null,
            title: `Sign in as ${account.email}`,
            "aria-label": `Sign in as ${account.display_name}, ${demoAccountMeta(account)}`,
            onclick: () => signInDemo(account),
          },
          h(
            "span",
            { className: "demo-account__avatar", style: { background: avatarColor(account.display_name) } },
            initial(account.display_name),
          ),
          h("span", { className: "demo-account__name" }, account.display_name),
          signingIn
            ? h("span", { className: "demo-account__meta" }, "Signing in...")
            : isAdmin(account)
              ? h("span", { className: "demo-account__badge" }, icon("shield", { size: 12 }), "Admin")
              : h("span", { className: "demo-account__meta" }, `· ${petCountLabel(account.pet_count)}`),
        );
      }),
    );
  }

  function signInDemo(account) {
    authenticate(() => api.demoLogin(account.email), {
      busyEmail: account.email,
      describeError: (error) => {
        if (error.status === 404) {
          // The account was deleted, or demo mode was turned off: refresh the list.
          loadDemoAccounts();
          return error.message === "Demo account not found"
            ? `${account.display_name}'s demo account no longer exists. Re-run ${DEMO_SEED_COMMAND} to seed it again.`
            : "Demo mode is off on this server: sign in with Google or Apple.";
        }
        return `Could not sign in as ${account.display_name}: ${error.message}`;
      },
    });
  }

  el.demoCopy.addEventListener("click", async () => {
    const copied = await copyText(DEMO_SEED_COMMAND);
    if (copied) {
      el.demoCopy.replaceChildren(icon("check"), "Copied");
      setTimeout(() => el.demoCopy.replaceChildren(icon("copy"), "Copy"), 2000);
    } else {
      window.getSelection()?.selectAllChildren(el.demoCommand);
      showToast("Copy is blocked here: the command is selected, press Ctrl+C / Cmd+C.", { tone: "warning" });
    }
  });

  // Account bar ------------------------------------------------------------------

  /**
   * Show the signed-in owner. `demoMode` adds the demo user switcher; a
   * platform admin also gets the link to the `/admin` console.
   */
  function renderAccount(owner, { demoMode }) {
    s.owner = owner;
    s.demoMode = demoMode;
    el.accountBar.hidden = !owner;
    if (el.adminLink) el.adminLink.hidden = !isAdmin(owner);
    if (!owner) return;
    el.accountName.textContent = owner.display_name;
    el.accountName.title = owner.email;
    el.accountAvatar.textContent = initial(owner.display_name);
    el.accountAvatar.style.background = avatarColor(owner.display_name);
    renderSwitcher();
  }

  function renderSwitcher() {
    const accounts = s.demoAccounts;
    const show = Boolean(s.owner) && s.demoMode && Array.isArray(accounts) && accounts.length > 0;
    el.switchWrap.hidden = !show;
    if (!show) {
      el.switchSelect.replaceChildren();
      return;
    }
    const current = s.owner.email;
    const options = accounts.map((account) =>
      h("option", { value: account.email }, `${account.display_name} · ${demoAccountMeta(account)}`),
    );
    if (!accounts.some((account) => account.email === current)) {
      options.unshift(h("option", { value: "", disabled: true }, "Switch to a demo user..."));
    }
    el.switchSelect.replaceChildren(...options);
    el.switchSelect.value = accounts.some((account) => account.email === current) ? current : "";
    el.switchSelect.disabled = s.accountBusy;
  }

  /** Disable the account bar controls while a sign-out or switch runs. */
  function setAccountBusy(busy) {
    s.accountBusy = busy;
    el.switchSelect.disabled = busy;
    el.signOut.disabled = busy;
    el.accountBar.setAttribute("aria-busy", String(busy));
  }

  el.switchSelect.addEventListener("change", () => {
    const email = el.switchSelect.value;
    if (!email || !s.owner || email === s.owner.email || s.accountBusy) return;
    onSwitchUser(email);
  });
  el.signOut.addEventListener("click", () => {
    if (!s.accountBusy) onSignOut();
  });

  return {
    show,
    hide,
    isShown,
    loadDemoAccounts,
    renderAccount,
    setAccountBusy,
    /** Restore the switcher to the current owner (after a failed switch). */
    resetSwitcher: renderSwitcher,
    displayNameFor: (email) => s.demoAccounts?.find((account) => account.email === email)?.display_name ?? email,
  };
}
