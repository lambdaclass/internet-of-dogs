/**
 * The whole app with fake services: session restore, sign-in, the live
 * overview kept current by WebSocket events, sign-out and expired sessions.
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
} from '@testing-library/react-native';

import App from '../App';
import type { FetchResponse } from '../src/api/client';
import { queryKeys } from '../src/api/queryKeys';
import type { Device, DeviceConfig, TelemetryPoint } from '../src/domain/types';
import { reply, type Reply } from '../test-utils/fetch';
import {
  createTestServices,
  OTHER_TOKEN,
  OWNER,
  session,
  TOKEN,
  type TestServiceOptions,
} from '../test-utils/services';

const LUNA = '3f2b8f6e-1c1a-4c3e-9a7e-0c9b1f2d4e5a';
const REX = '7a1c2d3e-4f50-4617-8293-a4b5c6d7e8f9';

const ME = 'GET /api/v1/auth/me';
const DEVICES = 'GET /api/v1/devices';
const PROVIDERS = 'GET /api/v1/auth/providers';
const LOGOUT = 'POST /api/v1/auth/logout';

function config(deviceId: string): DeviceConfig {
  return {
    device_id: deviceId,
    config_version: 1,
    tracking_mode: 'normal',
    normal_interval_s: 300,
    live_interval_s: 10,
    eco_interval_s: 1800,
    stationary_max_interval_s: 3600,
    stationary_radius_m: 25,
    gnss_timeout_warm_s: 75,
    gnss_timeout_cold_s: 90,
    max_batches_per_wake: 4,
  };
}

function device(id: string, name: string): Device {
  return {
    id,
    name,
    hardware_id: `hw-${name.toLowerCase()}`,
    created_at: '2026-12-01T10:00:00Z',
    has_token: true,
    battery_tier: 'normal',
    config: config(id),
    map_visibility: 'lost_only',
    approximate_location: true,
    is_lost: false,
    lost_since: null,
    lost_expires_at: null,
  };
}

function fix(
  deviceId: string,
  lat: number,
  recordedAt: string,
): TelemetryPoint {
  return {
    device_id: deviceId,
    recorded_at: recordedAt,
    received_at: recordedAt,
    latitude: lat,
    longitude: -58.3816,
    altitude_m: null,
    accuracy_m: 12,
    speed_mps: null,
    battery_pct: 82,
    signal_rssi: null,
  };
}

const signedInRoutes: Record<string, Reply | Reply[]> = {
  [ME]: reply(200, { owner: OWNER, demo_mode: false }),
  [DEVICES]: reply(200, { devices: [device(LUNA, 'Luna')] }),
  [`GET /api/v1/devices/${LUNA}/latest`]: reply(200, {
    telemetry: fix(LUNA, -34.6037, '2026-12-22T10:00:00Z'),
  }),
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
  return { ...context, user: userEvent.setup() };
}

it('restores a stored session and shows the overview', async () => {
  const { sockets, fetch } = await start();

  expect(await screen.findByText(OWNER.display_name)).toBeOnTheScreen();
  expect(screen.getByText(OWNER.email)).toBeOnTheScreen();
  expect(await screen.findByText('Luna')).toBeOnTheScreen();
  expect(
    await screen.findByText('-34.60370, -58.38160 · ±12 m · 82 %'),
  ).toBeOnTheScreen();
  expect(fetch.requests(DEVICES)[0]?.headers.Authorization).toBe(
    `Bearer ${TOKEN}`,
  );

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
  expect(await screen.findByText(OWNER.display_name)).toBeOnTheScreen();
});

it('without a stored session shows the sign-in screen, and no socket', async () => {
  const { sockets } = await start({ storedToken: null });

  expect(
    await screen.findByRole('button', { name: 'Continue with Google' }),
  ).toBeOnTheScreen();
  expect(sockets.sockets).toHaveLength(0);
});

it('applies live updates without refetching', async () => {
  const { sockets, fetch } = await start();
  await screen.findByText('-34.60370, -58.38160 · ±12 m · 82 %');
  const latest = `GET /api/v1/devices/${LUNA}/latest`;
  const deviceFetches = fetch.requests(DEVICES).length;
  const latestFetches = fetch.requests(latest).length;

  // `connected` refetches what is on screen (events may have been missed).
  await act(() => sockets.last().accept());
  await waitFor(() =>
    expect(fetch.requests(latest)).toHaveLength(latestFetches + 1),
  );
  expect(fetch.requests(DEVICES)).toHaveLength(deviceFetches + 1);
  await waitFor(() =>
    expect(screen.getByLabelText('Live updates: Live')).toBeOnTheScreen(),
  );

  await act(() =>
    sockets.last().receive({
      type: 'telemetry',
      telemetry: fix(LUNA, -34.61, '2026-12-22T10:05:00Z'),
      geofence_status: [],
      alerts_triggered: [],
    }),
  );
  expect(
    await screen.findByText('-34.61000, -58.38160 · ±12 m · 82 %'),
  ).toBeOnTheScreen();

  await act(() =>
    sockets
      .last()
      .receive({ type: 'device_created', device: device(REX, 'Rex') }),
  );
  expect(await screen.findByText('Rex')).toBeOnTheScreen();
  expect(await screen.findByTestId(`fix-${REX}`)).toHaveTextContent(
    'No fix yet',
  );

  await act(() =>
    sockets.last().receive({ type: 'device_deleted', device_id: LUNA }),
  );
  await waitFor(() => expect(screen.queryByText('Luna')).not.toBeOnTheScreen());
  expect(screen.getByText('Rex')).toBeOnTheScreen();

  // The events themselves fetched nothing (but Rex's first fix).
  expect(fetch.requests(DEVICES)).toHaveLength(deviceFetches + 1);
  expect(fetch.requests(latest)).toHaveLength(latestFetches + 1);
});

it('signs out: ends the session, closes the socket, forgets the data', async () => {
  const { user, sockets, storage, fetch, services } = await start();
  await screen.findByText('Luna');
  const socket = sockets.last();

  await user.press(screen.getByRole('button', { name: 'Sign out' }));

  expect(
    await screen.findByRole('button', { name: 'Continue with Google' }),
  ).toBeOnTheScreen();
  expect(fetch.requests(LOGOUT)).toHaveLength(1);
  expect(socket.closedWith).toBe(1000);
  expect(storage.token).toBeNull();
  expect(services.queryClient.getQueryData(queryKeys.devices)).toBeUndefined();
  expect(screen.queryByRole('alert')).not.toBeOnTheScreen();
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
  const { sockets, fetch } = await start();
  await screen.findByText('Luna');

  await act(() => sockets.last().refuse401());

  expect(
    await screen.findByLabelText('Live updates: Reconnecting…'),
  ).toBeOnTheScreen();
  expect(fetch.requests(ME)).toHaveLength(2);
  expect(screen.getByText('Luna')).toBeOnTheScreen();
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
});

it('offline at start: stays signed in and offers to retry', async () => {
  const { user, fetch } = await start({
    routes: { [ME]: new TypeError('Network request failed') },
  });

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
