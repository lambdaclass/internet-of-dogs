import Clipboard from '@react-native-clipboard/clipboard';
import {
  act,
  fireEvent,
  screen,
  userEvent,
  waitFor,
} from '@testing-library/react-native';

import { queryKeys } from '../src/api/queryKeys';
import type { Device, DevicesResponse } from '../src/domain/types';
import { DeviceDetailScreen } from '../src/screens/device/DeviceDetailScreen';
import type { FetchResponse } from '../src/api/client';
import { reply, type Reply } from '../test-utils/fetch';
import {
  device,
  deviceConfig,
  DEVICE_TOKEN,
  LUNA,
  minutesAgo,
  REX,
} from '../test-utils/fixtures';
import { renderStackScreen, spyOnAlert } from '../test-utils/navigation';
import { applyToCache } from '../test-utils/render';
import { createTestServices } from '../test-utils/services';

const DEVICES = 'GET /api/v1/devices';
const CONFIG = `PATCH /api/v1/devices/${LUNA}/config`;
const ROTATE = `POST /api/v1/devices/${LUNA}/rotate-token`;
const DELETE = `DELETE /api/v1/devices/${LUNA}`;
const SHARING = `PATCH /api/v1/devices/${LUNA}/sharing`;
const REPORT = `POST /api/v1/devices/${LUNA}/lost`;
const FOUND = `DELETE /api/v1/devices/${LUNA}/lost`;

const luna = device(LUNA, 'Luna', { battery_tier: 'low' });
const rex = device(REX, 'Rex');

afterEach(() => jest.restoreAllMocks());

async function start(
  routes: Record<string, Reply | Reply[]> = {},
  shown: Device = luna,
) {
  const context = createTestServices({
    routes: { [DEVICES]: reply(200, { devices: [shown, rex] }), ...routes },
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

describe('quick actions', () => {
  const RING = `POST /api/v1/devices/${LUNA}/ring`;
  const FAVORITE = `PATCH /api/v1/devices/${LUNA}/favorite`;
  const press = (user: ReturnType<typeof userEvent.setup>, name: string) =>
    user.press(screen.getByRole('button', { name }));

  it('marks the pet as a favorite', async () => {
    const context = await start({
      [FAVORITE]: reply(200, { ...luna, is_favorite: true }),
    });
    await press(context.user, 'Favorite Luna');
    expect(
      await screen.findByRole('button', { name: 'Remove Luna from favorites' }),
    ).toBeSelected();
    expect(context.fetch.requests(FAVORITE)[0]?.json).toEqual({
      is_favorite: true,
    });
    expect(cachedDevices(context)?.[0]?.is_favorite).toBe(true);
  });

  it('rings the collar, and says that the request is only queued', async () => {
    const ring_requested_at = new Date().toISOString();
    const { user } = await start({
      [RING]: reply(202, {
        device: { ...luna, ring_requested_at },
        ring_requested_at,
        delivery: 'queued',
        cooldown_seconds: 15,
      }),
    });
    expect(screen.getByText('Ring collar')).toBeOnTheScreen();
    expect(screen.queryByTestId('ring-status')).not.toBeOnTheScreen();
    expect(
      screen.getByText(/^Collars do not play a sound yet/),
    ).toBeOnTheScreen();

    await press(user, "Request a ring on Luna's collar");
    expect(await screen.findByTestId('ring-status')).toHaveTextContent(
      "Ring requested — queued for the collar's next check-in",
    );
    expect(screen.getByText(/^Queued \(1[45]s\)$/)).toBeOnTheScreen();
    expect(
      screen.getByRole('button', { name: 'Ring request for Luna queued' }),
    ).toBeDisabled();
  });

  it('says when it was last asked to ring', async () => {
    await start({}, { ...luna, ring_requested_at: minutesAgo(5) });
    expect(screen.getByTestId('ring-status')).toHaveTextContent(
      'Last ring requested 5 min ago',
    );
    expect(
      screen.getByRole('button', { name: "Request a ring on Luna's collar" }),
    ).toBeEnabled();
  });

  it('chooses the pet for the live map, or for its history', async () => {
    const { user, services } = await start();
    const { mapStore } = services;
    await press(user, 'History');
    expect(mapStore.getState()).toMatchObject({
      selectedDeviceId: LUNA,
      mapMode: 'history',
    });
    await press(user, 'View Luna on the map');
    expect(mapStore.getState()).toMatchObject({
      selectedDeviceId: LUNA,
      mapMode: 'live',
    });
  });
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

describe('reporting intervals', () => {
  const input = (name: string) => screen.getByLabelText(name);
  const write = (name: string, text: string) =>
    fireEvent.changeText(input(name), text);
  const button = (name: string) => screen.getByRole('button', { name });
  const save = () => button('Save intervals');
  const reset = () => button('Reset the intervals to the saved ones');

  it('shows the current ones and their limits, with nothing to save', async () => {
    await start();
    expect(input('Normal interval, seconds')).toHaveDisplayValue('300');
    expect(input('Live interval, seconds')).toHaveDisplayValue('30');
    expect(input('Eco interval, seconds')).toHaveDisplayValue('900');
    expect(input('Resting interval, seconds')).toHaveDisplayValue('1800');
    expect(input('Resting radius, meters')).toHaveDisplayValue('25');
    expect(screen.getByText('60–3600 s')).toBeOnTheScreen();
    expect(screen.getByText('5–500 m')).toBeOnTheScreen();
    expect(save()).toBeDisabled();
    expect(reset()).toBeDisabled();
  });

  it('saves only what changed, and updates the cached device', async () => {
    let respond: (response: FetchResponse) => void = () => {};
    const context = await start({
      [CONFIG]: () =>
        new Promise<FetchResponse>(resolve => {
          respond = resolve;
        }),
    });
    await write('Normal interval, seconds', ' 600 ');
    await write('Resting radius, meters', '40');
    // Typed again as it was: not a change.
    await write('Live interval, seconds', '030');
    await context.user.press(save());
    expect(context.fetch.requests(CONFIG).map(({ json }) => json)).toEqual([
      { normal_interval_s: 600, stationary_radius_m: 40 },
    ]);
    expect(save()).toBeBusy();
    expect(reset()).toBeDisabled();
    expect(input('Eco interval, seconds')).toHaveProp('editable', false);

    await act(async () =>
      respond(
        reply(
          200,
          deviceConfig(LUNA, {
            config_version: 2,
            normal_interval_s: 600,
            stationary_radius_m: 40,
          }),
        ),
      ),
    );
    // Never the old value while the reply reaches the screen.
    expect(input('Normal interval, seconds')).toHaveDisplayValue('600');
    await waitFor(() => expect(save()).not.toBeBusy());
    expect(save()).toBeDisabled();
    expect(reset()).toBeDisabled();
    expect(input('Normal interval, seconds')).toHaveDisplayValue('600');
    expect(input('Live interval, seconds')).toHaveDisplayValue('30');
    expect(cachedDevices(context)?.[0]?.config).toMatchObject({
      config_version: 2,
      normal_interval_s: 600,
      stationary_radius_m: 40,
    });
    // From the reply, without another request.
    expect(context.fetch.requests(DEVICES)).toHaveLength(1);

    // The next edit starts from what was saved.
    await write('Eco interval, seconds', '1200');
    expect(input('Normal interval, seconds')).toHaveDisplayValue('600');
    expect(save()).toBeEnabled();
  });

  it('says what is wrong, and does not send it', async () => {
    const { user, fetch } = await start();
    const problem = () => screen.getByRole('alert');
    await write('Normal interval, seconds', '30');
    expect(problem()).toHaveTextContent(
      'Normal interval must be a whole number, 60–3600 s.',
    );
    await write('Normal interval, seconds', '');
    expect(problem()).toHaveTextContent(/must be a whole number/);
    await write('Normal interval, seconds', '1000');
    expect(problem()).toHaveTextContent(
      'Normal interval must not be longer than the eco interval.',
    );
    expect(save()).toBeDisabled();
    await user.press(save());
    expect(fetch.requests(CONFIG)).toHaveLength(0);

    await write('Eco interval, seconds', '1200');
    expect(screen.queryByRole('alert')).not.toBeOnTheScreen();
    expect(save()).toBeEnabled();
  });

  it('Reset goes back to the saved ones', async () => {
    const { user, fetch } = await start();
    await write('Live interval, seconds', '7');
    await write('Eco interval, seconds', '1200');
    await user.press(reset());
    expect(input('Live interval, seconds')).toHaveDisplayValue('30');
    expect(input('Eco interval, seconds')).toHaveDisplayValue('900');
    expect(screen.queryByRole('alert')).not.toBeOnTheScreen();
    expect(fetch.requests(CONFIG)).toHaveLength(0);
  });

  it('keeps what was written when it fails, and says why', async () => {
    const { user } = await start({
      [CONFIG]: reply(500, { error: 'Internal server error' }),
    });
    await write('Eco interval, seconds', '1200');
    await user.press(save());
    expect(await screen.findByRole('alert')).toHaveTextContent(
      'Could not save the intervals: Internal server error',
    );
    expect(input('Eco interval, seconds')).toHaveDisplayValue('1200');
    expect(save()).toBeEnabled();
    // It was about the previous try.
    await write('Eco interval, seconds', '1300');
    expect(screen.queryByRole('alert')).not.toBeOnTheScreen();
  });

  it('follows a change made elsewhere, except where the person is writing', async () => {
    const { services } = await start();
    await write('Eco interval, seconds', '1200');
    await applyToCache(() =>
      services.queryClient.setQueryData<DevicesResponse>(queryKeys.devices, {
        devices: [
          {
            ...luna,
            config: deviceConfig(LUNA, {
              config_version: 2,
              live_interval_s: 60,
              eco_interval_s: 1000,
            }),
          },
          rex,
        ],
      }),
    );
    expect(input('Live interval, seconds')).toHaveDisplayValue('60');
    expect(input('Eco interval, seconds')).toHaveDisplayValue('1200');
  });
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

  await user.press(screen.getByRole('button', { name: 'Copy token' }));
  expect(Clipboard.setString).toHaveBeenLastCalledWith(DEVICE_TOKEN);
  expect(screen.getByText('Copied')).toBeOnTheScreen();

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

describe('sharing', () => {
  const visibility = (name: string) =>
    screen.getByRole('radio', { name: `Visibility: ${name}` });
  const approximate = () =>
    screen.getByRole('switch', { name: 'Approximate location' });

  it('changes who sees the pet, and explains it', async () => {
    let respond: (response: FetchResponse) => void = () => {};
    const context = await start({
      [SHARING]: () =>
        new Promise<FetchResponse>(resolve => {
          respond = resolve;
        }),
    });
    const { user, fetch } = context;
    expect(visibility('Lost only')).toBeChecked();
    // Only pets that are always on the map can be shown approximately.
    expect(approximate()).toBeDisabled();
    expect(
      screen.getByText(/Hidden from other users unless/),
    ).toBeOnTheScreen();

    await user.press(visibility('Community'));
    expect(fetch.requests(SHARING)[0]?.json).toEqual({
      map_visibility: 'community',
    });
    // Shown at once, and locked until the server answers.
    expect(visibility('Community')).toBeChecked();
    expect(visibility('Private')).toBeDisabled();

    await act(async () =>
      respond(reply(200, { ...luna, map_visibility: 'community' })),
    );
    await waitFor(() => expect(approximate()).toBeEnabled());
    expect(cachedDevices(context)?.[0]?.map_visibility).toBe('community');
    expect(screen.getByText(/an area of about 150 m/)).toBeOnTheScreen();

    // The current one is not a change.
    await user.press(visibility('Community'));
    expect(fetch.requests(SHARING)).toHaveLength(1);
  });

  it('turns the approximate location off', async () => {
    const shared = { ...luna, map_visibility: 'community' } as const;
    const { fetch } = await start(
      { [SHARING]: reply(200, { ...shared, approximate_location: false }) },
      shared,
    );
    expect(approximate()).toHaveProp('value', true);
    await fireEvent(approximate(), 'valueChange', false);
    expect(
      await screen.findByText(/always see Luna's exact location/),
    ).toBeOnTheScreen();
    expect(approximate()).toHaveProp('value', false);
    expect(fetch.requests(SHARING)[0]?.json).toEqual({
      approximate_location: false,
    });
  });

  it('goes back when the change fails, and says why', async () => {
    const { user } = await start({
      [SHARING]: reply(500, { error: 'Internal server error' }),
    });
    await user.press(visibility('Private'));
    expect(await screen.findByRole('alert')).toHaveTextContent(
      'Could not change the sharing: Internal server error',
    );
    expect(visibility('Lost only')).toBeChecked();
  });
});

describe('lost pet', () => {
  const inHours = (hours: number) =>
    new Date(Date.now() + hours * 3600_000).toISOString();
  const lostFor = (hours: number, overrides: Partial<Device> = {}): Device => ({
    ...luna,
    is_lost: true,
    lost_since: new Date().toISOString(),
    lost_expires_at: inHours(hours),
    config: deviceConfig(LUNA, { tracking_mode: 'live', config_version: 2 }),
    ...overrides,
  });
  const button = (name: string) => screen.getByRole('button', { name });
  const noButton = (name: string) =>
    expect(screen.queryByRole('button', { name })).not.toBeOnTheScreen();

  it('reports it for the chosen time after confirmation', async () => {
    const { user, alerts, fetch } = await start({
      [REPORT]: reply(200, lostFor(48)),
    });
    noButton('Mark as Found');
    expect(
      screen.getByRole('radio', { name: 'Report lasts: 24 h' }),
    ).toBeChecked();
    await user.press(screen.getByRole('radio', { name: 'Report lasts: 48 h' }));
    await user.press(button('Report Lost'));

    expect(alerts.alert).toHaveBeenCalledWith(
      'Report Luna as lost?',
      expect.stringMatching(/next 48 hours, anyone will see.*exact/),
      expect.anything(),
    );
    expect(alerts.button('Cancel').style).toBe('cancel');
    expect(fetch.requests(REPORT)).toHaveLength(0);

    await act(() => alerts.button('Report Lost').onPress?.());
    expect(await screen.findByTestId('lost-banner')).toHaveTextContent(
      /Reported lost until 20\d\d-\d\d-\d\d \d\d:\d\d.*Expires in 2 d\. Its exact location is shown on the public Lost & Found map/,
    );
    expect(fetch.requests(REPORT)[0]?.json).toEqual({ ttl_hours: 48 });
    noButton('Report Lost');
    // The server switched the collar to live tracking.
    expect(mode('Live')).toBeChecked();
  });

  it('warns that a private pet stays hidden', async () => {
    const { user, alerts } = await start(
      { [REPORT]: reply(200, lostFor(24, { map_visibility: 'private' })) },
      { ...luna, map_visibility: 'private' },
    );
    await user.press(button('Report Lost'));
    expect(alerts.alert.mock.lastCall?.[1]).toContain(
      'will not appear on any public map',
    );
    await act(() => alerts.button('Report Lost').onPress?.());
    expect(await screen.findByTestId('lost-banner')).toHaveTextContent(
      /Private: not shown on any public map/,
    );
  });

  it('marks it as found', async () => {
    const context = await start({ [FOUND]: reply(200, luna) }, lostFor(5));
    await context.user.press(button('Mark as Found'));
    expect(
      await screen.findByRole('button', { name: 'Report Lost' }),
    ).toBeOnTheScreen();
    expect(context.fetch.requests(FOUND)).toHaveLength(1);
    expect(screen.queryByTestId('lost-banner')).not.toBeOnTheScreen();
    expect(cachedDevices(context)?.[0]?.is_lost).toBe(false);
  });

  it('an expired report can be renewed or cleared', async () => {
    await start({}, lostFor(-3));
    expect(screen.queryByTestId('lost-banner')).not.toBeOnTheScreen();
    expect(
      screen.getByText(/The lost report expired 3 h ago/),
    ).toBeOnTheScreen();
    expect(button('Report Lost')).toBeEnabled();
    expect(button('Mark as Found')).toBeEnabled();
  });

  it('says when either request fails', async () => {
    const { user, alerts } = await start(
      {
        [REPORT]: new TypeError('Network request failed'),
        [FOUND]: reply(500, { error: 'Internal server error' }),
      },
      lostFor(-3),
    );
    await user.press(button('Report Lost'));
    await act(() => alerts.button('Report Lost').onPress?.());
    expect(await screen.findByRole('alert')).toHaveTextContent(
      /Could not report Luna as lost: Could not reach the server/,
    );
    await user.press(button('Mark as Found'));
    expect(
      await screen.findByText(
        'Could not mark Luna as found: Internal server error',
      ),
    ).toBeOnTheScreen();
  });
});
