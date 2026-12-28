import { createApiClient } from '../src/api/client';
import { createApi } from '../src/api/endpoints';
import { codeChallengeS256, MOBILE_OAUTH_REDIRECT_URL } from '../src/api/oauth';
import {
  createAuthStore,
  SESSION_EXPIRED_MESSAGE,
  type AuthBrowser,
} from '../src/state/authStore';
import type { FetchResponse } from '../src/api/client';
import { reply, routedFetch, type Reply } from '../test-utils/fetch';
import {
  BASE_URL,
  fakeBrowser,
  MemoryStorage,
  MOBILE_CODE,
  OTHER_TOKEN,
  OWNER,
  session,
  TOKEN,
} from '../test-utils/services';

const ME = 'GET /api/v1/auth/me';
const EXCHANGE = 'POST /api/v1/auth/oauth/mobile-exchange';
const DEMO = 'POST /api/v1/auth/demo-login';
const DEV = 'POST /api/v1/auth/dev-session';
const LOGOUT = 'POST /api/v1/auth/logout';
const DEVICES = 'GET /api/v1/devices';

function setup(
  options: {
    routes?: Record<string, Reply | Reply[]>;
    storedToken?: string | null;
    browser?: AuthBrowser;
  } = {},
) {
  const fetch = routedFetch(options.routes);
  const client = createApiClient({
    baseUrl: BASE_URL,
    fetchImpl: fetch.fetchImpl,
  });
  const api = createApi(client);
  const storage = new MemoryStorage(options.storedToken ?? null);
  const browser = options.browser ?? fakeBrowser();
  const push = { unregister: jest.fn(async () => {}) };
  const queryPersister = { removeClient: jest.fn(async () => {}) };
  const store = createAuthStore({
    client,
    api,
    storage,
    browser,
    push,
    queryPersister,
  });
  return { store, client, api, storage, browser, push, queryPersister, fetch };
}

const meReply = reply(200, { owner: OWNER, demo_mode: false });
const unauthorized = reply(401, { error: 'Authentication required' });

describe('bootstrap', () => {
  it('starts loading, and without a stored token is signed out', async () => {
    const { store, fetch } = setup();
    expect(store.getState().status).toBe('loading');

    await store.getState().bootstrap();

    expect(store.getState()).toMatchObject({
      status: 'unauthenticated',
      owner: null,
      token: null,
      error: null,
    });
    expect(fetch.sent).toHaveLength(0);
  });

  it('restores a stored session with GET /auth/me (Bearer)', async () => {
    const { store, client, fetch } = setup({
      storedToken: TOKEN,
      routes: { [ME]: meReply },
    });

    await store.getState().bootstrap();

    expect(store.getState()).toMatchObject({
      status: 'authenticated',
      owner: OWNER,
      token: TOKEN,
      error: null,
    });
    expect(client.getAuthToken()).toBe(TOKEN);
    expect(fetch.requests(ME)[0]?.headers.Authorization).toBe(
      `Bearer ${TOKEN}`,
    );
  });

  it('an expired stored session is cleared', async () => {
    const { store, client, storage } = setup({
      storedToken: TOKEN,
      routes: { [ME]: unauthorized },
    });

    await store.getState().bootstrap();

    expect(store.getState()).toMatchObject({
      status: 'unauthenticated',
      token: null,
      error: SESSION_EXPIRED_MESSAGE,
    });
    expect(storage.token).toBeNull();
    expect(client.getAuthToken()).toBeNull();
  });

  it('offline, the session is kept and the owner loads later', async () => {
    const { store, storage, fetch } = setup({
      storedToken: TOKEN,
      routes: { [ME]: new TypeError('Network request failed') },
    });

    await store.getState().bootstrap();

    expect(store.getState()).toMatchObject({
      status: 'authenticated',
      owner: null,
      token: TOKEN,
    });
    expect(store.getState().error).toMatch(/Could not reach the server/);
    expect(storage.token).toBe(TOKEN);

    fetch.route(ME, meReply);
    await expect(store.getState().verifySession()).resolves.toBe(true);
    expect(store.getState()).toMatchObject({ owner: OWNER, error: null });
  });

  it('a server error keeps the session too', async () => {
    const { store } = setup({
      storedToken: TOKEN,
      routes: { [ME]: reply(503, { error: 'Service unavailable' }) },
    });
    await store.getState().bootstrap();
    expect(store.getState()).toMatchObject({
      status: 'authenticated',
      error: 'Service unavailable',
    });
  });
});

/** The `code_challenge` of the start URL the browser was opened with. */
function challengeSent(browser: ReturnType<typeof fakeBrowser>, call = 0) {
  const [url] = browser.openAuth.mock.calls[call] ?? [];
  return /[?&]code_challenge=([A-Za-z0-9_-]{43})&/.exec(url ?? '')?.[1];
}

describe('signInWithOAuth', () => {
  it('opens /start?return_to=mobile in the system browser and exchanges the code', async () => {
    const browser = fakeBrowser({
      type: 'success',
      url: `${MOBILE_OAUTH_REDIRECT_URL}?code=${MOBILE_CODE}`,
    });
    const { store, client, storage, fetch } = setup({
      browser,
      routes: { [EXCHANGE]: reply(200, session()) },
    });
    await store.getState().bootstrap();

    const signingIn = store.getState().signInWithOAuth('google');
    expect(store.getState().pending).toBe('google');
    await signingIn;

    const challenge = challengeSent(browser);
    expect(browser.openAuth).toHaveBeenCalledWith(
      `${BASE_URL}/api/v1/auth/oauth/google/start?return_to=mobile` +
        `&code_challenge=${challenge}&code_challenge_method=S256`,
      'internetofdogs://auth/callback',
    );
    const [exchange] = fetch.requests(EXCHANGE);
    const { code_verifier: verifier } = exchange?.json as {
      code_verifier: string;
    };
    expect(exchange?.json).toEqual({
      code: MOBILE_CODE,
      code_verifier: verifier,
    });
    // The verifier answers the challenge, and was not in the browser's URL.
    expect(codeChallengeS256(verifier)).toBe(challenge);
    expect(browser.openAuth.mock.calls[0]?.[0]).not.toContain(verifier);
    expect(exchange?.headers).not.toHaveProperty('Authorization');
    expect(store.getState()).toMatchObject({
      status: 'authenticated',
      owner: OWNER,
      token: TOKEN,
      pending: null,
      error: null,
    });
    expect(storage.saves).toEqual([TOKEN]);
    expect(client.getAuthToken()).toBe(TOKEN);
  });

  it('every sign-in has a PKCE pair of its own, kept nowhere', async () => {
    const redirect = {
      type: 'success',
      url: `${MOBILE_OAUTH_REDIRECT_URL}?code=${MOBILE_CODE}`,
    };
    const browser = fakeBrowser(redirect, redirect);
    const refused = reply(401, { error: 'Invalid or expired sign-in code' });
    const { store, storage, fetch } = setup({
      browser,
      routes: { [EXCHANGE]: refused },
    });
    await store.getState().bootstrap();
    await store.getState().signInWithOAuth('google');
    await store.getState().signInWithOAuth('google');

    const verifiers = fetch
      .requests(EXCHANGE)
      .map(({ json }) => (json as { code_verifier: string }).code_verifier);
    expect(verifiers).toHaveLength(2);
    expect(verifiers[0]).not.toBe(verifiers[1]);
    expect(verifiers.map(codeChallengeS256)).toEqual([
      challengeSent(browser, 0),
      challengeSent(browser, 1),
    ]);
    expect(storage.saves).toEqual([]);
    expect(JSON.stringify(store.getState())).not.toContain(verifiers[1]);
  });

  it('Apple uses its own start URL', async () => {
    const browser = fakeBrowser({ type: 'cancel' });
    const { store } = setup({ browser });
    await store.getState().bootstrap();
    await store.getState().signInWithOAuth('apple');
    expect(browser.openAuth).toHaveBeenCalledWith(
      `${BASE_URL}/api/v1/auth/oauth/apple/start?return_to=mobile` +
        `&code_challenge=${challengeSent(browser)}&code_challenge_method=S256`,
      MOBILE_OAUTH_REDIRECT_URL,
    );
  });

  it('closing the browser is not an error', async () => {
    for (const type of ['cancel', 'dismiss']) {
      const { store, fetch } = setup({ browser: fakeBrowser({ type }) });
      await store.getState().bootstrap();
      await store.getState().signInWithOAuth('google');
      expect(store.getState()).toMatchObject({
        status: 'unauthenticated',
        pending: null,
        error: null,
      });
      expect(fetch.sent).toHaveLength(0);
    }
  });

  it.each([
    ['cancelled', null],
    [
      'invalid_state',
      'The sign-in expired or was already used. Please try again.',
    ],
    [
      'unverified_email',
      'Your Google account has no verified email address, so it cannot be used to sign in.',
    ],
    [
      'account_conflict',
      'This email address is already linked to a different Google account.',
    ],
    ['provider_error', 'Sign in with Google failed. Please try again.'],
    ['something_new', 'Sign in with Google failed. Please try again.'],
  ])('auth_error=%s', async (code, message) => {
    const { store, fetch } = setup({
      browser: fakeBrowser({
        type: 'success',
        url: `${MOBILE_OAUTH_REDIRECT_URL}?auth_error=${code}`,
      }),
    });
    await store.getState().bootstrap();
    await store.getState().signInWithOAuth('google');
    expect(store.getState()).toMatchObject({
      status: 'unauthenticated',
      pending: null,
      error: message,
    });
    expect(fetch.sent).toHaveLength(0);
  });

  it('an unexpected redirect is reported, and never exchanged', async () => {
    for (const url of [
      'internetofdogs://auth/callback',
      `internetofdogs://auth/callback?code=pts_${'0'.repeat(64)}`,
      `evil://auth/callback?code=${MOBILE_CODE}`,
    ]) {
      const { store, fetch } = setup({
        browser: fakeBrowser({ type: 'success', url }),
      });
      await store.getState().bootstrap();
      await store.getState().signInWithOAuth('apple');
      expect(store.getState().error).toBe(
        'Sign in with Apple returned an unexpected answer.',
      );
      expect(fetch.sent).toHaveLength(0);
    }
  });

  it('a used or expired code (401) is reported, the session store stays empty', async () => {
    const { store, storage } = setup({
      browser: fakeBrowser({
        type: 'success',
        url: `${MOBILE_OAUTH_REDIRECT_URL}?code=${MOBILE_CODE}`,
      }),
      routes: {
        [EXCHANGE]: reply(401, { error: 'Invalid or expired sign-in code' }),
      },
    });
    await store.getState().bootstrap();
    await store.getState().signInWithOAuth('google');
    expect(store.getState()).toMatchObject({
      status: 'unauthenticated',
      error: 'Invalid or expired sign-in code',
    });
    expect(storage.saves).toEqual([]);
  });

  it('without a browser, or when it fails, the error is shown', async () => {
    const browser = fakeBrowser(new Error('Another session is in progress'));
    browser.isAvailable.mockResolvedValueOnce(false);
    const { store } = setup({ browser });
    await store.getState().bootstrap();

    await store.getState().signInWithOAuth('google');
    expect(store.getState().error).toBe(
      'No browser is available for signing in.',
    );

    await store.getState().signInWithOAuth('google');
    expect(store.getState().error).toBe('Another session is in progress');
  });

  it('ignores a second sign-in while one is in progress', async () => {
    let finish: (value: { type: string }) => void = () => {};
    const browser = fakeBrowser();
    browser.openAuth.mockImplementationOnce(
      () =>
        new Promise(resolve => {
          finish = resolve;
        }),
    );
    const { store } = setup({ browser });
    await store.getState().bootstrap();

    const first = store.getState().signInWithOAuth('google');
    await store.getState().signInWithOAuth('apple');
    await store.getState().signInWithDemo('ana@demo.local');
    expect(browser.openAuth).toHaveBeenCalledTimes(1);
    expect(store.getState().pending).toBe('google');

    finish({ type: 'cancel' });
    await first;
    expect(store.getState().pending).toBeNull();
  });

  it('a Keychain failure still signs in for this run', async () => {
    const warn = jest.spyOn(console, 'warn').mockImplementation(() => {});
    const { store, storage } = setup({
      browser: fakeBrowser({
        type: 'success',
        url: `${MOBILE_OAUTH_REDIRECT_URL}?code=${MOBILE_CODE}`,
      }),
      routes: { [EXCHANGE]: reply(200, session()) },
    });
    storage.failSave = true;
    await store.getState().bootstrap();
    await store.getState().signInWithOAuth('google');
    expect(store.getState().status).toBe('authenticated');
    expect(warn).toHaveBeenCalled();
    warn.mockRestore();
  });
});

describe('demo and development sign-in', () => {
  it('signInWithDemo posts the email and stores the session', async () => {
    const { store, fetch, storage } = setup({
      routes: { [DEMO]: reply(200, session()) },
    });
    await store.getState().bootstrap();

    await store.getState().signInWithDemo('sofia@demo.local');

    expect(fetch.requests(DEMO)[0]?.json).toEqual({
      email: 'sofia@demo.local',
    });
    expect(store.getState()).toMatchObject({
      status: 'authenticated',
      token: TOKEN,
    });
    expect(storage.token).toBe(TOKEN);
  });

  it('signInWithDemo shows the server error', async () => {
    const { store } = setup({
      routes: { [DEMO]: reply(404, { error: 'Demo account not found' }) },
    });
    await store.getState().bootstrap();
    await store.getState().signInWithDemo('gone@demo.local');
    expect(store.getState()).toMatchObject({
      status: 'unauthenticated',
      error: 'Demo account not found',
    });
  });

  it('signInWithDev trims and sends display_name only when given', async () => {
    const { store, fetch } = setup({
      routes: {
        [DEV]: [reply(200, session()), reply(200, session(OTHER_TOKEN))],
      },
    });
    await store.getState().bootstrap();

    await store.getState().signInWithDev('  dev@example.com ', '  Dev  ');
    expect(fetch.requests(DEV)[0]?.json).toEqual({
      email: 'dev@example.com',
      display_name: 'Dev',
    });

    await store.getState().signOut();
    await store.getState().signInWithDev('dev@example.com', '   ');
    expect(fetch.requests(DEV)[1]?.json).toEqual({ email: 'dev@example.com' });
    expect(store.getState().token).toBe(OTHER_TOKEN);
  });

  it('a network failure says so', async () => {
    const { store } = setup({
      routes: { [DEV]: new TypeError('Network request failed') },
    });
    await store.getState().bootstrap();
    await store.getState().signInWithDev('dev@example.com');
    expect(store.getState().error).toMatch(/Could not reach the server/);
  });
});

describe('signOut', () => {
  async function signedIn(routes: Record<string, Reply | Reply[]> = {}) {
    const context = setup({
      storedToken: TOKEN,
      routes: { [ME]: meReply, ...routes },
    });
    await context.store.getState().bootstrap();
    return context;
  }

  it('ends the server session, then forgets the token', async () => {
    const { store, client, storage, fetch } = await signedIn({
      [LOGOUT]: reply(204),
    });

    await store.getState().signOut();

    expect(fetch.requests(LOGOUT)[0]?.headers.Authorization).toBe(
      `Bearer ${TOKEN}`,
    );
    expect(store.getState()).toMatchObject({
      status: 'unauthenticated',
      owner: null,
      token: null,
      error: null,
      pending: null,
    });
    expect(storage.token).toBeNull();
    expect(client.getAuthToken()).toBeNull();
  });

  it('removes the push token first, while the session still works', async () => {
    const { store, client, push, fetch } = await signedIn({
      [LOGOUT]: reply(204),
    });
    let during: { token: string | null; logouts: number } | undefined;
    push.unregister.mockImplementationOnce(async () => {
      during = {
        token: client.getAuthToken(),
        logouts: fetch.requests(LOGOUT).length,
      };
    });

    await store.getState().signOut();

    expect(during).toEqual({ token: TOKEN, logouts: 0 });
    expect(fetch.requests(LOGOUT)).toHaveLength(1);
  });

  it('works offline, and when the session had already expired', async () => {
    for (const logout of [
      new TypeError('Network request failed'),
      unauthorized,
    ]) {
      const { store, storage } = await signedIn({ [LOGOUT]: logout });
      await store.getState().signOut();
      expect(store.getState()).toMatchObject({
        status: 'unauthenticated',
        error: null,
      });
      expect(storage.token).toBeNull();
    }
  });

  it('shows progress while the server is asked', async () => {
    let respond: (response: FetchResponse) => void = () => {};
    let asked: () => void = () => {};
    const askedToLogOut = new Promise<void>(resolve => {
      asked = resolve;
    });
    const slowLogout: Reply = () => {
      asked();
      return new Promise<FetchResponse>(resolve => {
        respond = resolve;
      });
    };
    const { store } = await signedIn({ [LOGOUT]: slowLogout });

    const signingOut = store.getState().signOut();
    expect(store.getState()).toMatchObject({
      status: 'authenticated',
      pending: 'sign_out',
    });

    await askedToLogOut;
    expect(store.getState().pending).toBe('sign_out');
    respond(reply(204));
    await signingOut;
    expect(store.getState()).toMatchObject({
      status: 'unauthenticated',
      pending: null,
    });
  });

  it('does nothing when signed out', async () => {
    const { store, fetch } = setup();
    await store.getState().bootstrap();
    await store.getState().signOut();
    expect(fetch.sent).toHaveLength(0);
  });
});

describe('any 401 signs out', () => {
  it('a 401 to a request with the current token clears the session', async () => {
    const { store, api, storage, client } = setup({
      storedToken: TOKEN,
      routes: { [ME]: meReply, [DEVICES]: unauthorized },
    });
    await store.getState().bootstrap();

    await expect(api.listDevices()).rejects.toMatchObject({ status: 401 });

    expect(store.getState()).toMatchObject({
      status: 'unauthenticated',
      token: null,
      owner: null,
      error: SESSION_EXPIRED_MESSAGE,
    });
    expect(client.getAuthToken()).toBeNull();
    await Promise.resolve();
    expect(storage.token).toBeNull();
  });

  it('verifySession: a 401 signs out, a success refreshes the owner', async () => {
    const renamed = { ...OWNER, display_name: 'Ana B.' };
    const { store, fetch } = setup({
      storedToken: TOKEN,
      routes: {
        [ME]: [meReply, reply(200, { owner: renamed, demo_mode: false })],
      },
    });
    await store.getState().bootstrap();

    await expect(store.getState().verifySession()).resolves.toBe(true);
    expect(store.getState().owner).toEqual(renamed);

    fetch.route(ME, unauthorized);
    await expect(store.getState().verifySession()).resolves.toBe(false);
    expect(store.getState().status).toBe('unauthenticated');

    // Signed out: nothing to verify.
    await expect(store.getState().verifySession()).resolves.toBe(false);
  });
});

describe('updateProfile', () => {
  const PATCH_ME = 'PATCH /api/v1/auth/me';
  const renamed = { ...OWNER, community_handle: 'ana' };

  it('saves the handle and shows the new owner', async () => {
    const { store, fetch } = setup({
      storedToken: TOKEN,
      routes: {
        [ME]: meReply,
        [PATCH_ME]: reply(200, { owner: renamed, demo_mode: false }),
      },
    });
    await store.getState().bootstrap();
    await store.getState().updateProfile({ community_handle: 'ana' });
    expect(fetch.requests(PATCH_ME)[0]?.json).toEqual({
      community_handle: 'ana',
    });
    expect(store.getState().owner).toEqual(renamed);
  });

  it('a refusal rejects and changes nothing', async () => {
    const { store } = setup({
      storedToken: TOKEN,
      routes: { [ME]: meReply, [PATCH_ME]: reply(400, { error: 'Too long' }) },
    });
    await store.getState().bootstrap();
    await expect(
      store.getState().updateProfile({ community_handle: 'x'.repeat(41) }),
    ).rejects.toMatchObject({ status: 400 });
    expect(store.getState()).toMatchObject({ owner: OWNER, error: null });
  });

  it('a reply after signing out does not bring the owner back', async () => {
    let respond: (response: FetchResponse) => void = () => {};
    const { store } = setup({
      storedToken: TOKEN,
      routes: {
        [ME]: meReply,
        [PATCH_ME]: () =>
          new Promise<FetchResponse>(resolve => {
            respond = resolve;
          }),
      },
    });
    await store.getState().bootstrap();
    const saving = store.getState().updateProfile({ community_handle: 'ana' });
    await store.getState().signOut();
    respond(reply(200, { owner: renamed, demo_mode: false }));
    await saving;
    expect(store.getState().owner).toBeNull();
  });
});

describe('the data saved on the phone', () => {
  const signedIn = async (routes: Record<string, Reply | Reply[]> = {}) => {
    const context = setup({
      storedToken: TOKEN,
      routes: { [ME]: meReply, [LOGOUT]: reply(204), ...routes },
    });
    await context.store.getState().bootstrap();
    return context;
  };

  it('stays while the session does, also offline', async () => {
    const online = await signedIn();
    expect(online.queryPersister.removeClient).not.toHaveBeenCalled();
    const offline = await signedIn({
      [ME]: new TypeError('Network request failed'),
    });
    expect(offline.store.getState().status).toBe('authenticated');
    expect(offline.queryPersister.removeClient).not.toHaveBeenCalled();
  });

  it('is gone by the time signing out is over', async () => {
    const { store, queryPersister } = await signedIn();
    const removed = jest.fn();
    queryPersister.removeClient.mockImplementation(async () => {
      await Promise.resolve();
      expect(store.getState().status).toBe('authenticated');
      removed();
    });
    await store.getState().signOut();
    expect(removed).toHaveBeenCalledTimes(1);
    expect(store.getState().status).toBe('unauthenticated');
  });

  it('goes with a session that a 401 ended', async () => {
    const { api, queryPersister } = await signedIn({ [DEVICES]: unauthorized });
    await expect(api.listDevices()).rejects.toMatchObject({ status: 401 });
    expect(queryPersister.removeClient).toHaveBeenCalledTimes(1);
  });

  it('goes on start when the session is not there any more', async () => {
    const { store, queryPersister } = setup();
    await store.getState().bootstrap();
    expect(queryPersister.removeClient).toHaveBeenCalledTimes(1);
  });

  it('failing to remove it does not keep anybody signed in', async () => {
    const warn = jest.spyOn(console, 'warn').mockImplementation(() => {});
    const { store, storage, queryPersister } = await signedIn();
    queryPersister.removeClient.mockRejectedValue(new Error('Disk error'));
    await store.getState().signOut();
    expect(store.getState().status).toBe('unauthenticated');
    expect(storage.token).toBeNull();
    expect(warn).toHaveBeenCalledTimes(1);
    warn.mockRestore();
  });
});

it('clearError', async () => {
  const { store } = setup({
    routes: { [DEMO]: reply(403, { error: 'Nope' }) },
  });
  await store.getState().bootstrap();
  await store.getState().signInWithDemo('x@example.com');
  expect(store.getState().error).toBe('Nope');
  store.getState().clearError();
  expect(store.getState().error).toBeNull();
});
