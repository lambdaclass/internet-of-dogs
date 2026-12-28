/**
 * The whole app with fake services: session restore, sign-in, the pets and the
 * live map kept current by WebSocket events, the tabs, push notifications,
 * sign-out and expired sessions.
 *
 * @format
 */

import React from 'react';
import {
  act,
  render,
  screen,
  userEvent,
  waitFor,
  within,
} from '@testing-library/react-native';

import App from '../App';
import type { FetchResponse } from '../src/api/client';
import { queryKeys } from '../src/api/queryKeys';
import { reply, type Reply } from '../test-utils/fetch';
import { alert, device, fix, LUNA, REX } from '../test-utils/fixtures';
import { findAlertsBadge, settleTabs } from '../test-utils/render';
import {
  createTestServices,
  FakePush,
  type MemoryCacheStorage,
  OTHER_TOKEN,
  OWNER,
  session,
  TOKEN,
  type TestServiceOptions,
} from '../test-utils/services';

const ME = 'GET /api/v1/auth/me';
const DEVICES = 'GET /api/v1/devices';
const PROVIDERS = 'GET /api/v1/auth/providers';
const LOGOUT = 'POST /api/v1/auth/logout';
const REGISTER_PUSH = 'POST /api/v1/push/mobile-tokens';
const PUSH_ID = '0b6f1c52-5a7e-4c1b-9d55-2f7a4a1c9e10';
const DELETE_PUSH = `DELETE /api/v1/push/mobile-tokens/${PUSH_ID}`;

const signedInRoutes: Record<string, Reply | Reply[]> = {
  [ME]: reply(200, { owner: OWNER, demo_mode: false }),
  [DEVICES]: reply(200, { devices: [device(LUNA, 'Luna')] }),
  [`GET /api/v1/devices/${LUNA}/latest`]: reply(200, {
    telemetry: fix(LUNA, { recorded_at: '2026-12-22T10:00:00Z' }),
  }),
  [`GET /api/v1/devices/${LUNA}/alerts`]: reply(200, {
    device_id: LUNA,
    alerts: [alert('a1', LUNA)],
  }),
  [REGISTER_PUSH]: reply(201, { id: PUSH_ID }),
  [DELETE_PUSH]: reply(204),
  // No demo accounts: tests that end on the sign-in screen have nothing
  // left loading once the provider buttons show.
  [PROVIDERS]: reply(200, {
    providers: ['google', 'apple'],
    demo_mode: false,
    dev_auth_enabled: false,
  }),
  [LOGOUT]: reply(204),
};

async function start(options: TestServiceOptions = {}) {
  const context = createTestServices({
    storedToken: TOKEN,
    ...options,
    routes: { ...signedInRoutes, ...options.routes },
  });
  await render(<App services={context.services} />);
  await settleTabs();
  const user = userEvent.setup();
  return {
    ...context,
    user,
    /** Switch to the Map tab, once signed in. */
    openMap: async () => {
      await user.press(
        await screen.findByRole('button', { name: 'Map, tab, 2 of 5' }),
      );
      await settleTabs();
    },
    /** Switch to the Settings tab, once signed in. */
    openSettings: async () => {
      await user.press(
        await screen.findByRole('button', { name: 'Settings, tab, 5 of 5' }),
      );
      await settleTabs();
    },
  };
}

it('restores a stored session and shows the pets, then the map and settings', async () => {
  const { sockets, fetch, openMap, openSettings } = await start();

  expect(await screen.findByTestId(`pet-tile-${LUNA}`)).toHaveTextContent(
    /^Luna/,
  );
  expect(screen.queryByTestId('map')).not.toBeOnTheScreen();

  await openMap();
  expect(await screen.findByTestId(`marker-${LUNA}`)).toHaveProp('coordinate', {
    latitude: -34.6037,
    longitude: -58.3816,
  });
  expect(screen.getByText('Luna')).toBeOnTheScreen();
  expect(fetch.requests(DEVICES)[0]?.headers.Authorization).toBe(
    `Bearer ${TOKEN}`,
  );

  await openSettings();
  expect(screen.getByText(OWNER.display_name)).toBeOnTheScreen();
  expect(screen.getByText(OWNER.email)).toBeOnTheScreen();

  // The live socket connects with the session token.
  expect(sockets.last().token).toBe(TOKEN);
  expect(screen.getByLabelText('Live updates: Connecting…')).toBeOnTheScreen();
  await act(() => sockets.last().accept());
  expect(screen.getByLabelText('Live updates: Live')).toBeOnTheScreen();
});

it('shows a splash while the session is restored', async () => {
  let respond: (response: FetchResponse) => void = () => {};
  const slowMe: Reply = () =>
    new Promise<FetchResponse>(resolve => {
      respond = resolve;
    });
  await start({ routes: { [ME]: slowMe } });

  expect(screen.getByText('Restoring your session…')).toBeOnTheScreen();
  await act(async () =>
    respond(reply(200, { owner: OWNER, demo_mode: false })),
  );
  expect(await screen.findByText('Luna')).toBeOnTheScreen();
  await settleTabs();
});

it('without a stored session shows the sign-in screen, and no socket', async () => {
  const { sockets } = await start({ storedToken: null });

  expect(
    await screen.findByRole('button', { name: 'Continue with Google' }),
  ).toBeOnTheScreen();
  expect(sockets.sockets).toHaveLength(0);
});

it('applies live updates without refetching', async () => {
  const { sockets, fetch, openMap } = await start();
  await openMap();
  await screen.findByTestId(`marker-${LUNA}`);
  const latest = `GET /api/v1/devices/${LUNA}/latest`;
  const deviceFetches = fetch.requests(DEVICES).length;
  const latestFetches = fetch.requests(latest).length;

  // `connected` refetches what is on screen (events may have been missed).
  await act(() => sockets.last().accept());
  await waitFor(() =>
    expect(fetch.requests(latest)).toHaveLength(latestFetches + 1),
  );
  expect(fetch.requests(DEVICES)).toHaveLength(deviceFetches + 1);

  await act(() =>
    sockets.last().receive({
      type: 'telemetry',
      telemetry: fix(LUNA, {
        latitude: -34.61,
        recorded_at: '2026-12-22T10:05:00Z',
      }),
      geofence_status: [],
      alerts_triggered: [],
    }),
  );
  await waitFor(() =>
    expect(screen.getByTestId(`marker-${LUNA}`)).toHaveProp(
      'coordinate',
      expect.objectContaining({ latitude: -34.61 }),
    ),
  );

  await act(() =>
    sockets
      .last()
      .receive({ type: 'device_created', device: device(REX, 'Rex') }),
  );
  expect(await screen.findByText('Rex')).toBeOnTheScreen();
  expect(await screen.findByText('No fix yet')).toBeOnTheScreen();

  await act(() =>
    sockets.last().receive({ type: 'device_deleted', device_id: LUNA }),
  );
  await waitFor(() => expect(screen.queryByText('Luna')).not.toBeOnTheScreen());
  expect(screen.getByText('Rex')).toBeOnTheScreen();

  // The events themselves fetched nothing (but Rex's first fix).
  expect(fetch.requests(DEVICES)).toHaveLength(deviceFetches + 1);
  expect(fetch.requests(latest)).toHaveLength(latestFetches + 1);
});

const savedPets = (cacheStorage: MemoryCacheStorage) =>
  waitFor(
    () => expect([...cacheStorage.items.values()].join()).toContain('Luna'),
    { timeout: 3_000 },
  );
/** Longer than a save waits its turn. */
const afterLastSave = () =>
  act(
    () =>
      new Promise<void>(resolve => {
        setTimeout(resolve, 1_200);
      }),
  );

it('signs out: ends the session, closes the socket, forgets the data', async () => {
  const {
    user,
    sockets,
    storage,
    cacheStorage,
    fetch,
    services,
    openMap,
    openSettings,
  } = await start();
  await savedPets(cacheStorage);
  await openMap();
  await user.press(await screen.findByTestId(`pet-card-${LUNA}`));
  expect(services.mapStore.getState().selectedDeviceId).toBe(LUNA);
  const socket = sockets.last();
  await openSettings();

  await user.press(screen.getByRole('button', { name: 'Sign out' }));

  expect(
    await screen.findByRole('button', { name: 'Continue with Google' }),
  ).toBeOnTheScreen();
  expect(fetch.requests(LOGOUT)).toHaveLength(1);
  expect(socket.closedWith).toBe(1000);
  expect(storage.token).toBeNull();
  expect(services.queryClient.getQueryData(queryKeys.devices)).toBeUndefined();
  expect(services.mapStore.getState().selectedDeviceId).toBeNull();
  expect(screen.queryByRole('alert')).not.toBeOnTheScreen();
  expect(cacheStorage.items.size).toBe(0);
  await afterLastSave();
  expect(cacheStorage.items.size).toBe(0);
});

it('a session that expires takes the saved pets with it', async () => {
  const { sockets, cacheStorage, fetch } = await start();
  await savedPets(cacheStorage);
  fetch.route(ME, reply(401, { error: 'Authentication required' }));
  await act(() => sockets.last().refuse401());

  expect(
    await screen.findByRole('button', { name: 'Continue with Google' }),
  ).toBeOnTheScreen();
  expect(cacheStorage.items.size).toBe(0);
  await afterLastSave();
  expect(cacheStorage.items.size).toBe(0);
});

it('a 401 returns to sign-in and says the session expired', async () => {
  const { sockets, storage } = await start({
    routes: {
      [DEVICES]: reply(401, { error: 'Authentication required' }),
    },
  });

  expect(await screen.findByRole('alert')).toHaveTextContent(
    'Your session has expired. Please sign in again.',
  );
  expect(
    await screen.findByRole('button', { name: 'Continue with Google' }),
  ).toBeOnTheScreen();
  expect(sockets.last().closedWith).toBe(1000);
  expect(storage.token).toBeNull();
});

it('a refused socket checks the session, and signs out when it is gone', async () => {
  const { sockets, fetch } = await start();
  await screen.findByText('Luna');
  fetch.route(ME, reply(401, { error: 'Authentication required' }));

  await act(() => sockets.last().refuse401());

  expect(await screen.findByRole('alert')).toHaveTextContent(
    'Your session has expired. Please sign in again.',
  );
  expect(
    await screen.findByRole('button', { name: 'Continue with Google' }),
  ).toBeOnTheScreen();
  expect(fetch.requests(ME)).toHaveLength(2);
});

it('a refused socket with a valid session stays signed in', async () => {
  const { sockets, fetch, openSettings } = await start();
  await screen.findByText('Luna');
  await openSettings();

  await act(() => sockets.last().refuse401());

  expect(
    await screen.findByLabelText('Live updates: Reconnecting…'),
  ).toBeOnTheScreen();
  expect(fetch.requests(ME)).toHaveLength(2);
  expect(screen.getByText(OWNER.email)).toBeOnTheScreen();
});

it('has a tab with an icon for each part of the app', async () => {
  const { user } = await start();
  await findAlertsBadge();
  for (const name of [
    'Pets, tab, 1 of 5',
    'Map, tab, 2 of 5',
    'Alerts, tab, 1 not acknowledged',
    'Community, tab, 4 of 5',
    'Settings, tab, 5 of 5',
  ]) {
    expect(screen.getByRole('button', { name })).toBeOnTheScreen();
  }

  for (const [name, label] of [
    ['Pets', /^Pets, tab/],
    ['Map', /^Map, tab/],
    ['Alerts', /^Alerts, tab/],
    ['Community', /^Community, tab/],
    ['Settings', /^Settings, tab/],
  ] as const) {
    const tab = within(screen.getByRole('button', { name: label }));
    // Two, one over the other: React Navigation fades between the colors.
    const icons = tab.getAllByTestId(`tab-icon-${name}`);
    expect(icons).toHaveLength(2);
    expect(icons[0]).toHaveProp('width', 25);
    expect(icons[0]?.props.stroke).not.toBe(icons[1]?.props.stroke);
    expect(tab.getByText(name)).toBeOnTheScreen();
  }

  await user.press(screen.getByRole('button', { name: /^Community/ }));
  expect(await screen.findByTestId('community-map')).toBeOnTheScreen();
  await user.press(screen.getByRole('button', { name: /^Alerts/ }));
  expect(await screen.findByTestId('alert-a1')).toBeOnTheScreen();
  await settleTabs();
});

describe('push notifications', () => {
  const twoPets = {
    [DEVICES]: reply(200, {
      devices: [device(LUNA, 'Luna'), device(REX, 'Rex')],
    }),
  };
  const tapped = { device_id: REX, alert_id: 'a1' };

  it('registers this install once signed in, and removes it on sign-out', async () => {
    const { user, fetch, storage, openSettings } = await start({
      pushAdapter: new FakePush(),
    });
    await openSettings();
    expect(await screen.findByText(/^On\. This phone/)).toBeOnTheScreen();
    expect(storage.pushTokenId).toBe(PUSH_ID);

    await user.press(screen.getByRole('button', { name: 'Sign out' }));
    await screen.findByRole('button', { name: 'Continue with Google' });
    const order = fetch.sent.map(
      ({ method, url }) => `${method} ${url.replace(/^http:\/\/[^/]+/, '')}`,
    );
    expect(order).toContain(DELETE_PUSH);
    expect(order.indexOf(DELETE_PUSH)).toBeLessThan(order.indexOf(LOGOUT));
    expect(storage.pushTokenId).toBeNull();
  });

  it('does not ask anything before signing in', async () => {
    const pushAdapter = new FakePush();
    await start({ storedToken: null, pushAdapter });
    await screen.findByRole('button', { name: 'Continue with Google' });
    expect(pushAdapter.requestPermission).not.toHaveBeenCalled();
    expect(pushAdapter.getToken).not.toHaveBeenCalled();
  });

  it('notices a permission given in the system settings', async () => {
    const pushAdapter = new FakePush({ permission: 'denied' });
    const { appState, openSettings } = await start({ pushAdapter });
    await openSettings();
    expect(await screen.findByText(/^Off\. Allow/)).toBeOnTheScreen();

    pushAdapter.permission = 'granted';
    await act(async () => {
      appState.change('background');
      appState.change('active');
    });
    expect(await screen.findByText(/^On\. This phone/)).toBeOnTheScreen();
  });

  it('a tapped alert opens its pet on the map, over any screen', async () => {
    const pushAdapter = new FakePush();
    const { user, services } = await start({ pushAdapter, routes: twoPets });
    await user.press(await screen.findByTestId(`pet-tile-${LUNA}`));
    expect(await screen.findByText('hw-luna')).toBeOnTheScreen();

    await act(async () => pushAdapter.tap(tapped));
    expect(await screen.findByTestId(`pet-card-${REX}`)).toBeSelected();
    expect(services.mapStore.getState().selectedDeviceId).toBe(REX);
    // Back on the only map, not on a second one over the collar's screen.
    expect(screen.queryByText('hw-luna')).not.toBeOnTheScreen();
    expect(
      screen.getAllByTestId('map', { includeHiddenElements: true }),
    ).toHaveLength(1);

    // From another tab too.
    await user.press(screen.getByRole('button', { name: /^Settings/ }));
    expect(screen.queryByTestId('map')).not.toBeOnTheScreen();
    await act(async () => pushAdapter.tap({ ...tapped, device_id: LUNA }));
    expect(await screen.findByTestId(`pet-card-${LUNA}`)).toBeSelected();
    await settleTabs();
  });

  it('the alert that launched the app opens its pet on the map once restored', async () => {
    const pushAdapter = new FakePush();
    pushAdapter.launchedBy = tapped;
    const { openSettings, user } = await start({
      pushAdapter,
      routes: twoPets,
    });
    expect(await screen.findByTestId(`pet-card-${REX}`)).toBeSelected();

    // Only that once: the next session starts on the pets.
    await openSettings();
    await user.press(screen.getByRole('button', { name: 'Sign out' }));
    await screen.findByRole('button', { name: 'Continue with Google' });
  });
});

it('signing in connects the socket with the new session', async () => {
  const { user, sockets } = await start({
    storedToken: null,
    routes: {
      [PROVIDERS]: reply(200, {
        providers: [],
        demo_mode: true,
        dev_auth_enabled: false,
      }),
      'GET /api/v1/auth/demo-accounts': reply(200, {
        demo_mode: true,
        accounts: [
          {
            email: 'sofia@demo.local',
            display_name: 'Sofía',
            pet_count: 1,
            role: 'owner',
          },
        ],
      }),
      'POST /api/v1/auth/demo-login': reply(200, session(OTHER_TOKEN)),
    },
  });

  await user.press(
    await screen.findByRole('button', { name: 'Sign in as Sofía' }),
  );

  expect(await screen.findByText('Luna')).toBeOnTheScreen();
  expect(sockets.last().token).toBe(OTHER_TOKEN);
  await settleTabs();
});

it('offline at start: stays signed in and offers to retry', async () => {
  const { user, fetch, openSettings } = await start({
    routes: { [ME]: new TypeError('Network request failed') },
  });
  await openSettings();

  expect(await screen.findByTestId('session-error')).toHaveTextContent(
    /Could not reach the server/,
  );
  expect(
    screen.getByText('Signed in. Your account has not loaded yet.'),
  ).toBeOnTheScreen();

  fetch.route(ME, reply(200, { owner: OWNER, demo_mode: false }));
  await user.press(screen.getByRole('button', { name: 'Retry' }));
  expect(await screen.findByText(OWNER.display_name)).toBeOnTheScreen();
  expect(screen.queryByTestId('session-error')).not.toBeOnTheScreen();
});
