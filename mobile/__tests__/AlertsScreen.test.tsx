/** The alerts tab inside the real navigator, with its badge. */

import React from 'react';
import {
  act,
  fireEvent,
  screen,
  userEvent,
  waitFor,
  within,
} from '@testing-library/react-native';

import type { FetchResponse } from '../src/api/client';
import { syncQueryCache } from '../src/api/wsCacheSync';
import type { Alert } from '../src/domain/types';
import { RootNavigator } from '../src/navigation/RootNavigator';
import { reply, type Reply } from '../test-utils/fetch';
import {
  alert,
  device,
  fix,
  LUNA,
  minutesAgo,
  REX,
} from '../test-utils/fixtures';
import {
  applyToCache,
  renderWithServices,
  settleTabs,
} from '../test-utils/render';
import { createTestServices, TOKEN } from '../test-utils/services';

const DEVICES = 'GET /api/v1/devices';
const alertsOf = (id: string) => `GET /api/v1/devices/${id}/alerts`;
const ackOf = (deviceId: string, id: string) =>
  `POST /api/v1/devices/${deviceId}/alerts/${id}/ack`;

const LEFT = alert('a-left', LUNA, { recorded_at: minutesAgo(4) });
const RETURNED = alert('a-returned', LUNA, {
  alert_type: 'entered_safe_zone',
  message: "Luna entered safe zone 'Home' (3.0 m from center)",
  recorded_at: minutesAgo(180),
  acknowledged_at: minutesAgo(120),
});
const LOW = alert('a-low', REX, {
  alert_type: 'low_battery',
  message: 'Rex battery is low (18 %)',
  recorded_at: minutesAgo(30),
});

const inbox = (deviceId: string, alerts: Alert[]) =>
  reply(200, { device_id: deviceId, alerts });

async function start(routes: Record<string, Reply | Reply[]> = {}) {
  const context = createTestServices({
    routes: {
      [DEVICES]: reply(200, {
        devices: [device(LUNA, 'Luna'), device(REX, 'Rex')],
      }),
      [`GET /api/v1/devices/${LUNA}/latest`]: reply(200, {
        telemetry: fix(LUNA),
      }),
      [`GET /api/v1/devices/${REX}/latest`]: reply(200, {
        telemetry: fix(REX),
      }),
      [alertsOf(LUNA)]: inbox(LUNA, [LEFT, RETURNED]),
      [alertsOf(REX)]: inbox(REX, [LOW]),
      ...routes,
    },
  });
  const { queryClient, liveSocket } = context.services;
  syncQueryCache(liveSocket, queryClient);
  liveSocket.connect(TOKEN);
  await renderWithServices(<RootNavigator />, context.services);
  await settleTabs();
  const user = userEvent.setup();
  return {
    ...context,
    user,
    openAlerts: async () => {
      await user.press(
        await screen.findByRole('button', { name: /^Alerts, tab/ }),
      );
      await settleTabs();
    },
    receive: (frame: unknown) =>
      applyToCache(() => context.sockets.last().receive(frame)),
  };
}

const alertsTab = () => screen.getByRole('button', { name: /^Alerts, tab/ });
const row = (id: string) => within(screen.getByTestId(`alert-${id}`));
const rowIds = () =>
  screen
    .getAllByTestId(/^alert-a-/)
    .map(({ props }) => props.testID.replace('alert-', ''));

it('lists the alerts of every pet, newest first', async () => {
  const { openAlerts, fetch } = await start();
  await openAlerts();

  await screen.findByTestId('alert-a-low');
  expect(rowIds()).toEqual(['a-left', 'a-low', 'a-returned']);
  expect(fetch.requests(alertsOf(LUNA))[0]?.url).toContain('limit=50');

  expect(screen.getByTestId('alert-a-left')).toHaveTextContent(
    /Left safe zone.*4 min ago.*Luna.*120\.0 m from center/,
  );
  expect(
    row('a-left').getByRole('button', { name: 'Acknowledge' }),
  ).toBeOnTheScreen();
  expect(row('a-low').getByText('Low battery')).toBeOnTheScreen();
  expect(row('a-returned').getByText('Acknowledged 2 h ago')).toBeOnTheScreen();
  expect(
    row('a-returned').queryByRole('button', { name: 'Acknowledge' }),
  ).not.toBeOnTheScreen();
});

it('the tab counts what is not acknowledged, on any screen, live', async () => {
  const { receive } = await start();
  expect(
    await screen.findByRole('button', {
      name: 'Alerts, tab, 2 not acknowledged',
    }),
  ).toHaveTextContent('2Alerts');

  await receive({
    type: 'telemetry',
    telemetry: fix(REX),
    geofence_status: [],
    alerts_triggered: [alert('a-new', REX)],
  });
  expect(alertsTab()).toHaveTextContent('3Alerts');

  // Acknowledged on another device.
  for (const [id, deviceId] of [
    ['a-new', REX],
    ['a-low', REX],
    ['a-left', LUNA],
  ] as const) {
    await receive({
      type: 'alert_acknowledged',
      device_id: deviceId,
      alert: alert(id, deviceId, { acknowledged_at: minutesAgo(0) }),
    });
  }
  expect(
    screen.getByRole('button', { name: 'Alerts, tab, 3 of 5' }),
  ).toBeOnTheScreen();
  // The badge fades out.
  await settleTabs();
  expect(alertsTab()).toHaveTextContent('Alerts');
});

it('acknowledges an alert from the reply, without fetching the list again', async () => {
  let respond: (response: FetchResponse) => void = () => {};
  const { user, openAlerts, fetch } = await start({
    [ackOf(LUNA, 'a-left')]: () =>
      new Promise<FetchResponse>(resolve => {
        respond = resolve;
      }),
  });
  await openAlerts();
  await screen.findByTestId('alert-a-left');
  const listFetches = fetch.requests(alertsOf(LUNA)).length;
  await user.press(row('a-left').getByRole('button', { name: 'Acknowledge' }));
  expect(row('a-left').getByRole('button', { name: 'Acknowledge' })).toBeBusy();

  await act(async () =>
    respond(reply(200, { ...LEFT, acknowledged_at: new Date().toISOString() })),
  );
  expect(
    await row('a-left').findByText('Acknowledged just now'),
  ).toBeOnTheScreen();
  expect(alertsTab()).toHaveTextContent('1Alerts');
  expect(fetch.requests(ackOf(LUNA, 'a-left'))).toHaveLength(1);
  expect(fetch.requests(alertsOf(LUNA))).toHaveLength(listFetches);
});

it('says when an alert could not be acknowledged', async () => {
  const { user, openAlerts } = await start({
    [ackOf(REX, 'a-low')]: new TypeError('Network request failed'),
  });
  await openAlerts();
  await screen.findByTestId('alert-a-low');
  await user.press(row('a-low').getByRole('button', { name: 'Acknowledge' }));
  expect(await row('a-low').findByRole('alert')).toHaveTextContent(
    /Could not acknowledge the alert: Could not reach the server/,
  );
  expect(
    row('a-low').getByRole('button', { name: 'Acknowledge' }),
  ).toBeEnabled();
});

it('shows one pet only, until that pet is deleted', async () => {
  const { user, openAlerts, receive } = await start();
  await openAlerts();
  await screen.findByTestId('alert-a-low');
  const filter = (name: string) =>
    screen.getByRole('radio', { name: `Show alerts of: ${name}` });
  expect(filter('All pets')).toBeChecked();

  await user.press(filter('Rex'));
  expect(filter('Rex')).toBeChecked();
  expect(rowIds()).toEqual(['a-low']);

  await receive({ type: 'device_deleted', device_id: REX });
  expect(rowIds()).toEqual(['a-left', 'a-returned']);
});

it('pressing an alert shows its pet on the live map', async () => {
  const { user, openAlerts, services } = await start();
  // Even if the map was replaying another pet's route.
  await act(() => services.mapStore.getState().enterHistory(LUNA));
  await openAlerts();
  await screen.findByTestId('alert-a-low');
  await user.press(row('a-low').getByText('Rex battery is low (18 %)'));

  expect(services.mapStore.getState()).toMatchObject({
    selectedDeviceId: REX,
    mapMode: 'live',
    followMode: true,
  });
  await settleTabs();
  expect(screen.getByTestId(`pet-card-${REX}`)).toBeSelected();
  expect(screen.queryByTestId('alerts-list')).not.toBeOnTheScreen();
});

it('refreshes when pulled down', async () => {
  const { openAlerts, fetch } = await start();
  await openAlerts();
  await screen.findByTestId('alert-a-low');
  const listFetches = fetch.requests(alertsOf(REX)).length;
  const another = alert('a-another', LUNA, { recorded_at: minutesAgo(1) });
  fetch.route(alertsOf(LUNA), inbox(LUNA, [another, LEFT]));

  await fireEvent(screen.getByTestId('alerts-list'), 'refresh');
  expect(await screen.findByTestId('alert-a-another')).toBeOnTheScreen();
  await waitFor(() =>
    expect(screen.getByTestId('alerts-list')).toHaveProp('refreshing', false),
  );
  expect(fetch.requests(alertsOf(REX))).toHaveLength(listFetches + 1);
});

it('shows what did load when one pet fails, and retries', async () => {
  const { user, openAlerts, fetch } = await start({
    [alertsOf(REX)]: reply(500, { error: 'Internal server error' }),
  });
  await openAlerts();
  expect(await screen.findByRole('alert')).toHaveTextContent(
    'Could not load your alerts: Internal server error',
  );
  expect(rowIds()).toEqual(['a-left', 'a-returned']);

  fetch.route(alertsOf(REX), inbox(REX, [LOW]));
  await user.press(screen.getByRole('button', { name: 'Retry' }));
  expect(await screen.findByTestId('alert-a-low')).toBeOnTheScreen();
  expect(screen.queryByRole('alert')).not.toBeOnTheScreen();
});

it('explains an empty inbox', async () => {
  const { openAlerts } = await start({
    [alertsOf(LUNA)]: inbox(LUNA, []),
    [alertsOf(REX)]: inbox(REX, []),
  });
  await openAlerts();
  expect(await screen.findByTestId('alerts-empty')).toBeOnTheScreen();
  expect(alertsTab()).toHaveAccessibleName('Alerts, tab, 3 of 5');
});
