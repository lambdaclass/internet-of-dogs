// Sign-in screen, demo quick logins and the signed-in account bar.
//
// Every login is a real `POST /api/v1/auth/login`: the server answers with an
// HttpOnly session cookie, so no session token is ever read or stored here.
// Demo accounts (listed only while the server runs with DEMO_MODE=true) are
// ordinary accounts seeded by `scripts/simulate_community.py` with the
// documented local demo password below; the server never returns passwords.
//
// Security: names and emails from the API are rendered with `textContent`
// (via the `h` helper) only.

import { copyText, h, icon } from "./dom.js";

/** Documented password of the local `@demo.local` accounts. */
export const DEMO_PASSWORD = "demo-pet-tracker";
export const DEMO_EMAIL_SUFFIX = "@demo.local";
export const DEMO_SEED_COMMAND = "python3 scripts/simulate_community.py";

const MIN_PASSWORD_LENGTH = 8;
const AVATAR_COLORS = ["#2563eb", "#9333ea", "#db2777", "#ea580c", "#0891b2", "#4f46e5", "#ca8a04", "#0d9488"];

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

/**
 * @param {object} options
 * @param {object} options.api REST client.
 * @param {object} options.elements DOM nodes of the auth screen and account bar.
 * @param {() => Promise<void>} options.onAuthenticated Called after a successful
 *   login or registration; rejects if the session could not be started.
 * @param {(email: string) => void} options.onSwitchUser Demo user picked in the account bar.
 * @param {() => void} options.onSignOut Sign out clicked in the account bar.
 * @param {(text: string, options?: object) => void} options.showToast
 */
export function createAuth({ api, elements: el, onAuthenticated, onSwitchUser, onSignOut, showToast }) {
  const s = {
    tab: "login",
    busy: false,
    accountBusy: false,
    /** null: not in demo mode (or not loaded); otherwise the listed accounts. */
    demoAccounts: null,
    demoRequest: 0,
    owner: null,
    demoMode: false,
  };

  // Auth screen ----------------------------------------------------------------

  const isShown = () => !el.screen.hidden;

  function setError(message) {
    el.error.textContent = message ?? "";
    el.error.hidden = !message;
  }

  function setTab(tab, { focus = false } = {}) {
    s.tab = tab;
    const login = tab === "login";
    el.tabLogin.setAttribute("aria-selected", String(login));
    el.tabRegister.setAttribute("aria-selected", String(!login));
    el.tabLogin.tabIndex = login ? 0 : -1;
    el.tabRegister.tabIndex = login ? -1 : 0;
    el.loginForm.hidden = !login;
    el.registerForm.hidden = login;
    setError(null);
    if (focus) (login ? el.loginEmail : el.registerName).focus();
  }

  function setBusy(busy, label) {
    s.busy = busy;
    el.loginSubmit.disabled = busy;
    el.registerSubmit.disabled = busy;
    el.loginSubmit.textContent = busy && s.tab === "login" ? (label ?? "Signing in...") : "Sign in";
    el.registerSubmit.textContent = busy && s.tab === "register" ? "Creating account..." : "Create account";
    el.screen.setAttribute("aria-busy", String(busy));
    for (const button of el.demoList.querySelectorAll("button")) button.disabled = busy;
  }

  /**
   * Show the sign-in screen. Idempotent: when it is already visible only the
   * message changes, so a retry never wipes what the user is typing.
   */
  function show({ message = null } = {}) {
    if (!isShown()) {
      el.loginForm.reset();
      el.registerForm.reset();
      for (const input of el.screen.querySelectorAll("input")) input.removeAttribute("aria-invalid");
      setBusy(false);
      el.screen.hidden = false;
      setTab("login");
      setError(message);
      el.loginEmail.focus({ preventScroll: true });
    } else {
      setError(message);
    }
    loadDemoAccounts();
  }

  function hide() {
    el.screen.hidden = true;
    setError(null);
    // Never keep typed passwords in the DOM once signed in.
    el.loginPassword.value = "";
    el.registerPassword.value = "";
  }

  function invalid(input, message) {
    input.setAttribute("aria-invalid", "true");
    input.focus();
    setError(message);
  }

  async function authenticate(action, { busyLabel, describeError }) {
    if (s.busy) return;
    setError(null);
    setBusy(true, busyLabel);
    try {
      await action();
      await onAuthenticated();
    } catch (error) {
      setError(describeError(error));
    } finally {
      setBusy(false);
    }
  }

  el.tabLogin.addEventListener("click", () => setTab("login", { focus: true }));
  el.tabRegister.addEventListener("click", () => setTab("register", { focus: true }));
  // Arrow keys move between the two tabs (WAI-ARIA tabs pattern).
  for (const tab of [el.tabLogin, el.tabRegister]) {
    tab.addEventListener("keydown", (event) => {
      if (event.key !== "ArrowLeft" && event.key !== "ArrowRight") return;
      event.preventDefault();
      const next = s.tab === "login" ? "register" : "login";
      setTab(next);
      (next === "login" ? el.tabLogin : el.tabRegister).focus();
    });
  }
  for (const input of el.screen.querySelectorAll("input")) {
    input.addEventListener("input", () => input.removeAttribute("aria-invalid"));
  }

  el.loginForm.addEventListener("submit", (event) => {
    event.preventDefault();
    const email = el.loginEmail.value.trim();
    const password = el.loginPassword.value;
    if (!email) return invalid(el.loginEmail, "Enter your email.");
    if (!password) return invalid(el.loginPassword, "Enter your password.");
    authenticate(() => api.login(email, password), {
      describeError: (error) =>
        error.status === 401 ? "Wrong email or password." : `Could not sign in: ${error.message}`,
    });
  });

  el.registerForm.addEventListener("submit", (event) => {
    event.preventDefault();
    const name = el.registerName.value.trim();
    const email = el.registerEmail.value.trim();
    const password = el.registerPassword.value;
    if (!name) return invalid(el.registerName, "Enter a display name.");
    if (!email) return invalid(el.registerEmail, "Enter your email.");
    if (password.length < MIN_PASSWORD_LENGTH) {
      return invalid(el.registerPassword, `The password must have at least ${MIN_PASSWORD_LENGTH} characters.`);
    }
    authenticate(() => api.register(email, password, name), {
      busyLabel: "Creating account...",
      describeError: (error) => {
        if (error.status === 409) {
          el.registerEmail.setAttribute("aria-invalid", "true");
          return "An account with this email already exists. Sign in instead.";
        }
        return error.status === 400 ? error.message : `Could not create the account: ${error.message}`;
      },
    });
  });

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
      ...ordered.map((account) =>
        h(
          "button",
          {
            type: "button",
            className: isAdmin(account) ? "demo-account demo-account--admin" : "demo-account",
            disabled: s.busy,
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
          isAdmin(account)
            ? h("span", { className: "demo-account__badge" }, icon("shield", { size: 12 }), "Admin")
            : h("span", { className: "demo-account__meta" }, `· ${petCountLabel(account.pet_count)}`),
        ),
      ),
    );
  }

  function signInDemo(account) {
    if (s.tab !== "login") setTab("login");
    authenticate(() => api.login(account.email, DEMO_PASSWORD), {
      busyLabel: `Signing in as ${account.display_name}...`,
      describeError: (error) =>
        error.status === 401
          ? `${account.display_name}'s password is not the demo password. Re-run ${DEMO_SEED_COMMAND} to reset the demo accounts.`
          : `Could not sign in: ${error.message}`,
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

  function initial(name) {
    const first = String(name ?? "").trim().codePointAt(0);
    return first ? String.fromCodePoint(first).toUpperCase() : "?";
  }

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

  setTab("login");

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
