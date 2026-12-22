import { act, screen, userEvent, waitFor } from '@testing-library/react-native';

import { queryKeys } from '../src/api/queryKeys';
import type { DevicesResponse } from '../src/domain/types';
import { DeviceDetailScreen } from '../src/screens/device/DeviceDetailScreen';
import type { FetchResponse } from '../src/api/client';
import { reply, type Reply } from '../test-utils/fetch';
import {
  device,
  deviceConfig,
  DEVICE_TOKEN,
  LUNA,
  REX,
} from '../test-utils/fixtures';
import { renderStackScreen, spyOnAlert } from '../test-utils/navigation';
import { applyToCache } from '../test-utils/render';
import { createTestServices } from '../test-utils/services';

const DEVICES = 'GET /api/v1/devices';
const CONFIG = `PATCH /api/v1/devices/${LUNA}/config`;
const ROTATE = `POST /api/v1/devices/${LUNA}/rotate-token`;
const DELETE = `DELETE /api/v1/devices/${LUNA}`;

const luna = device(LUNA, 'Luna', { battery_tier: 'low' });
const rex = device(REX, 'Rex');

afterEach(() => jest.restoreAllMocks());

async function start(routes: Record<string, Reply | Reply[]> = {}) {
  const context = createTestServices({
    routes: { [DEVICES]: reply(200, { devices: [luna, rex] }), ...routes },
  });
  const alerts = spyOnAlert();
  await renderStackScreen(
    'DeviceDetail',
    DeviceDetailScreen,
    { deviceId: LUNA },
    context.services,
  );
  await screen.findByText('hw-luna');
  return { ...context, alerts, user: userEvent.setup() };
}

const cachedDevices = (services: ReturnType<typeof createTestServices>) =>
  services.services.queryClient.getQueryData<DevicesResponse>(queryKeys.devices)
    ?.devices;

/** Everything TanStack Query remembers, to check that a secret is not in it. */
const everythingCached = ({
  services,
}: ReturnType<typeof createTestServices>) =>
  JSON.stringify([
    services.queryClient
      .getQueryCache()
      .getAll()
      .map(query => query.state),
    services.queryClient
      .getMutationCache()
      .getAll()
      .map(mutation => mutation.state),
  ]);

const mode = (name: string) =>
  screen.getByRole('radio', { name: `Tracking mode: ${name}` });

it('shows what the server knows about the collar', async () => {
  await start();
  expect(screen.getByText('Luna')).toBeOnTheScreen();
  expect(screen.getByText('Low')).toBeOnTheScreen();
  expect(screen.getByText('1')).toBeOnTheScreen();
  expect(screen.getByText('Set')).toBeOnTheScreen();
  expect(mode('Normal')).toBeChecked();
});

it('changes the tracking mode and updates the cached device', async () => {
  const context = await start({
    [CONFIG]: reply(
      200,
      deviceConfig(LUNA, { tracking_mode: 'live', config_version: 2 }),
    ),
  });
  await context.user.press(mode('Live'));

  await waitFor(() => expect(mode('Live')).toBeChecked());
  expect(context.fetch.requests(CONFIG)[0]?.json).toEqual({
    tracking_mode: 'live',
  });
  expect(await screen.findByText('2')).toBeOnTheScreen();
  expect(cachedDevices(context)?.[0]?.config.tracking_mode).toBe('live');
  // From the reply, without another request.
  expect(context.fetch.requests(DEVICES)).toHaveLength(1);

  // The current mode is not a change.
  await context.user.press(mode('Live'));
  expect(context.fetch.requests(CONFIG)).toHaveLength(1);
});

it('keeps the mode when the change fails, and says why', async () => {
  const { user } = await start({
    [CONFIG]: reply(400, { error: 'normal_interval_s must be ...' }),
  });
  await user.press(mode('Eco'));
  expect(await screen.findByRole('alert')).toHaveTextContent(
    'Could not change the mode: normal_interval_s must be ...',
  );
  expect(mode('Normal')).toBeChecked();
});

it('rotates the token after confirmation and shows it once', async () => {
  const context = await start({
    [ROTATE]: reply(200, { device_id: LUNA, device_token: DEVICE_TOKEN }),
  });
  const { user, alerts, fetch } = context;
  await user.press(screen.getByRole('button', { name: 'Rotate Token' }));

  // Nothing happens before the confirmation.
  expect(alerts.alert).toHaveBeenCalledWith(
    'Rotate the token?',
    expect.stringContaining('stops working immediately'),
    expect.anything(),
  );
  expect(alerts.button('Cancel').style).toBe('cancel');
  expect(fetch.requests(ROTATE)).toHaveLength(0);

  await act(() => alerts.button('Rotate').onPress?.());
  expect(await screen.findByTestId('device-token')).toHaveTextContent(
    DEVICE_TOKEN,
  );
  expect(everythingCached(context)).not.toContain(DEVICE_TOKEN);

  await user.press(screen.getByRole('button', { name: 'Done, I saved it' }));
  expect(screen.queryByText(DEVICE_TOKEN)).not.toBeOnTheScreen();
  expect(
    screen.getByRole('button', { name: 'Rotate Token' }),
  ).toBeOnTheScreen();
});

it('says when the token could not be rotated', async () => {
  const { user, alerts } = await start({
    [ROTATE]: new TypeError('Network request failed'),
  });
  await user.press(screen.getByRole('button', { name: 'Rotate Token' }));
  await act(() => alerts.button('Rotate').onPress?.());
  expect(await screen.findByRole('alert')).toHaveTextContent(
    /Could not rotate the token: Could not reach the server/,
  );
});

it('deletes the collar after confirmation, and goes back', async () => {
  const context = await start({ [DELETE]: reply(204) });
  const { user, alerts, fetch } = context;
  await user.press(screen.getByRole('button', { name: 'Delete Collar' }));
  expect(alerts.alert.mock.lastCall?.[1]).toContain('cannot be undone');
  expect(fetch.requests(DELETE)).toHaveLength(0);

  fetch.route(DEVICES, reply(200, { devices: [rex] }));
  await act(() => alerts.button('Delete').onPress?.());
  expect(await screen.findByText('Main screen')).toBeOnTheScreen();
  expect(fetch.requests(DELETE)).toHaveLength(1);
  expect(cachedDevices(context)?.map(({ id }) => id)).toEqual([REX]);
});

it('a collar that is already gone counts as deleted', async () => {
  const { user, alerts, fetch } = await start({
    [DELETE]: reply(404, { error: 'Device not found' }),
  });
  fetch.route(DEVICES, reply(200, { devices: [rex] }));
  await user.press(screen.getByRole('button', { name: 'Delete Collar' }));
  await act(() => alerts.button('Delete').onPress?.());
  expect(await screen.findByText('Main screen')).toBeOnTheScreen();
});

it('stays when the deletion fails', async () => {
  const { user, alerts } = await start({
    [DELETE]: reply(500, { error: 'Internal server error' }),
  });
  await user.press(screen.getByRole('button', { name: 'Delete Collar' }));
  await act(() => alerts.button('Delete').onPress?.());
  expect(await screen.findByRole('alert')).toHaveTextContent(
    'Could not delete the collar: Internal server error',
  );
  expect(screen.getByText('hw-luna')).toBeOnTheScreen();
});

it('does not call its own deletion missing when the live event comes first', async () => {
  let respond: (response: FetchResponse) => void = () => {};
  const { user, alerts, services } = await start({
    [DELETE]: () =>
      new Promise<FetchResponse>(resolve => {
        respond = resolve;
      }),
  });
  await user.press(screen.getByRole('button', { name: 'Delete Collar' }));
  await act(() => alerts.button('Delete').onPress?.());
  await applyToCache(() =>
    services.queryClient.setQueryData<DevicesResponse>(queryKeys.devices, {
      devices: [rex],
    }),
  );
  expect(screen.getByLabelText('Loading the collar')).toBeOnTheScreen();
  expect(screen.queryByRole('alert')).not.toBeOnTheScreen();
  await act(async () => respond(reply(204)));
  expect(await screen.findByText('Main screen')).toBeOnTheScreen();
});

it('says when the collar was deleted elsewhere', async () => {
  const { services } = await start();
  await applyToCache(() =>
    services.queryClient.setQueryData<DevicesResponse>(queryKeys.devices, {
      devices: [rex],
    }),
  );
  expect(screen.getByRole('alert')).toHaveTextContent(
    'This collar no longer exists.',
  );
});
