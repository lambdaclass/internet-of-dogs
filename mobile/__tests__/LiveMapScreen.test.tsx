/** The map screen inside the real navigator, with a mocked native map. */

import React from 'react';
import {
  act,
  fireEvent,
  screen,
  userEvent,
  waitFor,
} from '@testing-library/react-native';
import { onlineManager } from '@tanstack/react-query';

import { queryKeys } from '../src/api/queryKeys';
import { syncQueryCache } from '../src/api/wsCacheSync';
import type { Device, TelemetryPoint } from '../src/domain/types';
import { RootNavigator } from '../src/navigation/RootNavigator';
import { reply, type Reply } from '../test-utils/fetch';
import {
  device,
  deviceConfig,
  fix,
  LUNA,
  minutesAgo,
  REX,
  walk,
} from '../test-utils/fixtures';
import { spyOnAlert } from '../test-utils/navigation';
import {
  applyToCache,
  renderWithServices,
  settleTabs,
} from '../test-utils/render';
import { createTestServices, ME_AT, TOKEN } from '../test-utils/services';

const DEVICES = 'GET /api/v1/devices';
const latestOf = (id: string) => `GET /api/v1/devices/${id}/latest`;
const historyOf = (id: string) => `GET /api/v1/devices/${id}/history`;

const camera: Record<
  'animateCamera' | 'animateToRegion' | 'fitToCoordinates',
  jest.Mock
> = jest.requireMock('react-native-maps').__camera;

beforeEach(() => jest.clearAllMocks());
afterEach(() => jest.restoreAllMocks());

interface Pet {
  device: Device;
  point: TelemetryPoint | null;
}

const LUNA_PET: Pet = { device: device(LUNA, 'Luna'), point: fix(LUNA) };
const REX_PET: Pet = {
  device: device(REX, 'Rex', {
    battery_tier: 'low',
    is_lost: true,
    config: deviceConfig(REX, { tracking_mode: 'eco' }),
  }),
  point: fix(REX, {
    latitude: -34.65,
    longitude: -58.45,
    battery_pct: 15,
    recorded_at: minutesAgo(90),
  }),
};

async function start(pets: Pet[], routes: Record<string, Reply> = {}) {
  const context = createTestServices({
    routes: {
      [DEVICES]: reply(200, { devices: pets.map(pet => pet.device) }),
      ...Object.fromEntries(
        pets.map(pet => [
          latestOf(pet.device.id),
          pet.point === null
            ? reply(404, { error: 'No telemetry found for device' })
            : reply(200, { telemetry: pet.point }),
        ]),
      ),
      ...routes,
    },
  });
  const { queryClient, liveSocket } = context.services;
  syncQueryCache(liveSocket, queryClient);
  liveSocket.connect(TOKEN);
  await renderWithServices(<RootNavigator />, context.services);
  const user = userEvent.setup();
  await user.press(screen.getByRole('button', { name: /^Map, tab/ }));
  await settleTabs();
  return {
    ...context,
    user,
    receive: (frame: unknown) =>
      applyToCache(() => context.sockets.last().receive(frame)),
  };
}

const telemetry = (point: TelemetryPoint) => ({
  type: 'telemetry',
  telemetry: point,
  geofence_status: [],
  alerts_triggered: [],
});

it('marks every pet that has a fix, with its status', async () => {
  const BONA = '11111111-2222-4333-8444-555555555555';
  await start([
    LUNA_PET,
    REX_PET,
    { device: device(BONA, 'Bona'), point: null },
  ]);

  expect(await screen.findByLabelText('Luna, online, Normal mode')).toHaveProp(
    'coordinate',
    { latitude: -34.6037, longitude: -58.3816 },
  );
  const rex = await screen.findByLabelText(
    'Rex, lost, offline, Eco mode, low battery',
  );
  expect(rex).toHaveTextContent('RLOSTECOLOW');

  // No fix, no marker; the strip still lists the pet.
  expect(await screen.findByText('No fix yet')).toBeOnTheScreen();
  expect(screen.queryByTestId(`marker-${BONA}`)).not.toBeOnTheScreen();
  expect(screen.getByTestId(`pet-card-${REX}`)).toHaveTextContent(
    /Rex.*LOST.*Offline · Eco.*Low battery 15 %.*Last fix 2 h ago/,
  );
});

it('moves the marker and the camera with live fixes', async () => {
  const { receive, fetch } = await start([LUNA_PET, REX_PET]);
  await screen.findByTestId(`marker-${LUNA}`);

  // First it goes to the selected pet, zoomed in.
  await waitFor(() => expect(camera.animateToRegion).toHaveBeenCalledTimes(1));
  expect(camera.animateToRegion.mock.lastCall[0]).toMatchObject({
    latitude: -34.6037,
    latitudeDelta: 0.005,
  });
  expect(camera.animateCamera).not.toHaveBeenCalled();
  const fetches = fetch.sent.length;

  await receive(telemetry(fix(LUNA, { latitude: -34.61 })));
  expect(screen.getByTestId(`marker-${LUNA}`)).toHaveProp('coordinate', {
    latitude: -34.61,
    longitude: -58.3816,
  });
  // Then it only pans.
  expect(camera.animateCamera).toHaveBeenCalledTimes(1);
  expect(camera.animateCamera.mock.lastCall[0]).toEqual({
    center: { latitude: -34.61, longitude: -58.3816 },
  });

  // Another pet's fix moves its marker, not the camera.
  await receive(telemetry(fix(REX, { latitude: -34.7 })));
  expect(screen.getByTestId(`marker-${REX}`)).toHaveProp(
    'coordinate',
    expect.objectContaining({ latitude: -34.7 }),
  );
  expect(camera.animateCamera).toHaveBeenCalledTimes(1);
  expect(camera.animateToRegion).toHaveBeenCalledTimes(1);
  expect(fetch.sent).toHaveLength(fetches);
});

it('updates the marker when the mode changes and the pet is found', async () => {
  const { receive } = await start([LUNA_PET, REX_PET]);
  await screen.findByTestId(`marker-${REX}`);

  await receive({
    type: 'config_updated',
    config: deviceConfig(REX, { tracking_mode: 'live', config_version: 2 }),
  });
  await receive(telemetry(fix(REX)));
  expect(
    screen.getByLabelText('Rex, lost, online, Live mode, low battery'),
  ).toBeOnTheScreen();

  await receive({
    type: 'device_updated',
    // Marking it as found also ends the live tracking.
    device: device(REX, 'Rex', {
      is_lost: false,
      config: deviceConfig(REX, { config_version: 3 }),
    }),
  });
  expect(screen.getByLabelText('Rex, online, Normal mode')).toBeOnTheScreen();
});

it('a manual pan stops following until the toggle is pressed', async () => {
  const { user, receive } = await start([LUNA_PET]);
  await waitFor(() => expect(camera.animateToRegion).toHaveBeenCalled());
  const toggle = screen.getByRole('switch', {
    name: 'Follow the selected pet',
  });
  expect(toggle).toBeChecked();

  await fireEvent(screen.getByTestId('map'), 'panDrag', {});
  expect(toggle).not.toBeChecked();
  await receive(telemetry(fix(LUNA, { latitude: -34.62 })));
  expect(camera.animateCamera).not.toHaveBeenCalled();

  await user.press(toggle);
  expect(toggle).toBeChecked();
  expect(camera.animateCamera.mock.lastCall[0]).toEqual({
    center: { latitude: -34.62, longitude: -58.3816 },
  });
});

describe('Center on me', () => {
  const AROUND_ME = {
    latitude: expect.closeTo(ME_AT.latitude, 6),
    longitude: expect.closeTo(ME_AT.longitude, 6),
    latitudeDelta: 0.005,
    longitudeDelta: 0.005,
  };
  const button = () => screen.getByRole('button', { name: 'Center on me' });
  const toggle = () =>
    screen.getByRole('switch', { name: 'Follow the selected pet' });

  it('goes to the person and stops following the pet', async () => {
    const { user, location, receive } = await start([LUNA_PET]);
    await waitFor(() => expect(camera.animateToRegion).toHaveBeenCalled());
    // Nothing is asked before the button is pressed.
    expect(location.locate).not.toHaveBeenCalled();
    expect(screen.getByTestId('map')).toHaveProp('showsUserLocation', false);

    await user.press(button());
    expect(camera.animateToRegion.mock.lastCall[0]).toEqual(AROUND_ME);
    expect(screen.getByTestId('map')).toHaveProp('showsUserLocation', true);
    expect(toggle()).not.toBeChecked();

    // The pet's next fix does not take the camera back; the toggle does.
    await receive(telemetry(fix(LUNA, { latitude: -34.62 })));
    expect(camera.animateCamera).not.toHaveBeenCalled();
    await user.press(toggle());
    expect(camera.animateCamera.mock.lastCall[0]).toEqual({
      center: { latitude: -34.62, longitude: -58.3816 },
    });
  });

  it.each([
    ['denied', 'Location is off', false],
    ['unavailable', 'Could not find your location', true],
  ] as const)(
    'when it is %s says so, and keeps following',
    async (status, title, shown) => {
      const { user, location } = await start([LUNA_PET]);
      await waitFor(() => expect(camera.animateToRegion).toHaveBeenCalled());
      const alerts = spyOnAlert();
      location.result = { status };

      await user.press(button());
      expect(alerts.alert).toHaveBeenCalledTimes(1);
      expect(alerts.alert).toHaveBeenCalledWith(title, expect.any(String));
      expect(camera.animateToRegion).toHaveBeenCalledTimes(1);
      expect(toggle()).toBeChecked();
      expect(button()).toBeEnabled();
      expect(screen.getByTestId('map')).toHaveProp('showsUserLocation', shown);
    },
  );

  it('waits for one position at a time', async () => {
    const { user, location } = await start([LUNA_PET]);
    await waitFor(() => expect(camera.animateToRegion).toHaveBeenCalled());
    let answer: () => void = () => {};
    location.locate.mockImplementationOnce(
      () =>
        new Promise(resolve => {
          answer = () => resolve(location.result);
        }),
    );
    await user.press(button());
    expect(button()).toBeDisabled();
    expect(button()).toBeBusy();
    expect(toggle()).toBeChecked();

    await act(async () => answer());
    expect(button()).toBeEnabled();
    expect(camera.animateToRegion.mock.lastCall[0]).toEqual(AROUND_ME);
  });

  it('says nothing once the map is gone', async () => {
    const { user, location, services } = await start([LUNA_PET]);
    await waitFor(() => expect(camera.animateToRegion).toHaveBeenCalled());
    const alerts = spyOnAlert();
    let answer: () => void = () => {};
    location.locate.mockImplementationOnce(
      () =>
        new Promise(resolve => {
          answer = () => resolve({ status: 'denied' });
        }),
    );
    await user.press(button());
    await screen.unmount();
    services.mapStore.getState().reset();
    await act(async () => answer());
    expect(alerts.alert).not.toHaveBeenCalled();
    expect(services.mapStore.getState().followMode).toBe(true);
  });
});

it('chooses a pet from its marker or its card', async () => {
  const { user, services } = await start([LUNA_PET, REX_PET]);
  const rexMarker = await screen.findByTestId(`marker-${REX}`);
  await waitFor(() => expect(camera.animateToRegion).toHaveBeenCalled());
  expect(screen.getByTestId(`pet-card-${LUNA}`)).toBeSelected();

  await fireEvent.press(rexMarker);
  expect(services.mapStore.getState().selectedDeviceId).toBe(REX);
  expect(screen.getByTestId(`pet-card-${REX}`)).toBeSelected();
  expect(camera.animateCamera.mock.lastCall[0]).toEqual({
    center: { latitude: -34.65, longitude: -58.45 },
  });

  await user.press(screen.getByTestId(`pet-card-${LUNA}`));
  expect(screen.getByTestId(`pet-card-${LUNA}`)).toBeSelected();
});

it('frames every pet while the selected one has no fix', async () => {
  await start([{ ...LUNA_PET, point: null }, REX_PET]);
  await waitFor(() => expect(camera.animateToRegion).toHaveBeenCalled());
  expect(camera.animateToRegion.mock.lastCall[0]).toMatchObject({
    latitude: -34.65,
  });
});

it('replays a route on the map, then returns to the live pets', async () => {
  const points = walk(LUNA, 600);
  const { user } = await start([LUNA_PET, REX_PET], {
    [historyOf(LUNA)]: reply(200, { device_id: LUNA, count: 600, points }),
  });
  await screen.findByTestId(`marker-${REX}`);
  await waitFor(() => expect(camera.animateToRegion).toHaveBeenCalledTimes(1));

  await user.press(screen.getByRole('button', { name: 'History' }));
  const line = await screen.findByTestId('route-line');
  // Drawn thinned, played back in full.
  expect(line.props.coordinates.length).toBeLessThanOrEqual(500);
  expect(line.props.coordinates[0]).toEqual({
    latitude: points[0]?.latitude,
    longitude: points[0]?.longitude,
  });
  expect(screen.getByText(/1 \/ 600/)).toBeOnTheScreen();
  expect(screen.queryByTestId(`marker-${REX}`)).not.toBeOnTheScreen();
  expect(screen.queryByTestId('follow-toggle')).not.toBeOnTheScreen();
  // The camera frames the route.
  expect(camera.animateToRegion).toHaveBeenCalledTimes(2);

  const drawn = line.props.coordinates;
  await user.press(screen.getByRole('button', { name: 'Next' }));
  expect(screen.getByTestId('playback-marker')).toHaveProp('coordinate', {
    latitude: points[1]?.latitude,
    longitude: points[1]?.longitude,
  });
  // Playback leaves the line alone: the same array, so no native update.
  expect(screen.getByTestId('route-line').props.coordinates).toBe(drawn);

  await user.press(screen.getByRole('button', { name: 'Close' }));
  expect(screen.getByTestId(`marker-${REX}`)).toBeOnTheScreen();
  expect(screen.queryByTestId('route-line')).not.toBeOnTheScreen();
  // Back at the pet's own zoom level.
  expect(camera.animateToRegion).toHaveBeenCalledTimes(3);
  expect(camera.animateToRegion.mock.lastCall[0]).toMatchObject({
    latitude: -34.6037,
    latitudeDelta: 0.005,
  });
});

it('leaves history when the replayed pet is deleted', async () => {
  const { user, receive } = await start([LUNA_PET, REX_PET], {
    [historyOf(LUNA)]: reply(200, {
      device_id: LUNA,
      count: 3,
      points: walk(LUNA, 3),
    }),
  });
  await screen.findByTestId(`marker-${REX}`);
  await user.press(screen.getByRole('button', { name: 'History' }));
  await screen.findByTestId('route-line');

  await receive({ type: 'device_deleted', device_id: LUNA });
  expect(screen.queryByTestId('history-sheet')).not.toBeOnTheScreen();
  expect(screen.getByTestId(`marker-${REX}`)).toBeOnTheScreen();
});

it('opens the details of the selected pet', async () => {
  const { user } = await start([LUNA_PET, REX_PET]);
  await user.press(await screen.findByTestId(`pet-card-${REX}`));
  await user.press(screen.getByRole('button', { name: 'Details' }));
  expect(await screen.findByText('hw-rex')).toBeOnTheScreen();
});

it('the selected pet can become a favorite and ring from its card', async () => {
  const favorite = `PATCH /api/v1/devices/${REX}/favorite`;
  const ring = `POST /api/v1/devices/${REX}/ring`;
  const requestedAt = new Date().toISOString();
  const { user, fetch } = await start([LUNA_PET, REX_PET], {
    [favorite]: reply(200, { ...REX_PET.device, is_favorite: true }),
    [ring]: reply(202, {
      device: {
        ...REX_PET.device,
        is_favorite: true,
        ring_requested_at: requestedAt,
      },
      ring_requested_at: requestedAt,
      delivery: 'queued',
      cooldown_seconds: 15,
    }),
  });
  await screen.findByTestId(`pet-card-${REX}`);
  // Only the selected pet has them.
  expect(screen.getByTestId(`favorite-${LUNA}`)).toBeOnTheScreen();
  expect(screen.queryByTestId(`favorite-${REX}`)).not.toBeOnTheScreen();

  await user.press(screen.getByTestId(`pet-card-${REX}`));
  expect(screen.queryByTestId(`ring-${LUNA}`)).not.toBeOnTheScreen();
  await user.press(screen.getByRole('button', { name: 'Favorite Rex' }));
  expect(
    await screen.findByRole('button', { name: 'Remove Rex from favorites' }),
  ).toBeSelected();
  expect(fetch.requests(favorite)[0]?.json).toEqual({ is_favorite: true });
  // It stays in its place, and selected.
  expect(
    screen.getAllByTestId(/^pet-card-/).map(({ props }) => props.testID),
  ).toEqual([`pet-card-${LUNA}`, `pet-card-${REX}`]);
  expect(screen.getByTestId(`pet-card-${REX}`)).toBeSelected();

  await user.press(
    screen.getByRole('button', { name: "Request a ring on Rex's collar" }),
  );
  expect(await screen.findByText(/^Queued \(1[45]s\)$/)).toBeOnTheScreen();
  expect(
    screen.getByRole('button', { name: 'Ring request for Rex queued' }),
  ).toBeDisabled();
  expect(fetch.requests(ring)).toHaveLength(1);
});

it('the selected pet can be reported lost and found from its card', async () => {
  const lost = `POST /api/v1/devices/${LUNA}/lost`;
  const found = `DELETE /api/v1/devices/${LUNA}/lost`;
  const lostLuna: Device = {
    ...LUNA_PET.device,
    map_visibility: 'private',
    is_lost: true,
    lost_since: minutesAgo(0),
    lost_expires_at: minutesAgo(-24 * 60),
  };
  const luna: Pet = {
    ...LUNA_PET,
    device: { ...LUNA_PET.device, map_visibility: 'private' },
  };
  const { user, fetch } = await start([luna, REX_PET], {
    [lost]: reply(200, lostLuna),
    [found]: reply(200, luna.device),
  });
  const alerts = spyOnAlert();
  await screen.findByTestId(`marker-${LUNA}`);
  // Only the selected pet has the button.
  expect(screen.queryByTestId(`lost-toggle-${REX}`)).not.toBeOnTheScreen();

  await user.press(screen.getByRole('button', { name: 'Report Luna as lost' }));
  expect(alerts.alert).toHaveBeenCalledWith(
    'Report Luna as lost?',
    expect.stringMatching(/^Luna's sharing is Private/),
    expect.anything(),
  );
  await act(async () => alerts.button('Report Lost').onPress?.());
  expect(await screen.findByLabelText(/^Luna, lost, online/)).toBeOnTheScreen();
  expect(fetch.requests(lost)[0]?.json).toEqual({ ttl_hours: 24 });

  await user.press(screen.getByRole('button', { name: 'Mark Luna as found' }));
  expect(await screen.findByLabelText(/^Luna, online/)).toBeOnTheScreen();
  expect(fetch.requests(found)).toHaveLength(1);
  expect(screen.getByTestId(`pet-card-${LUNA}`)).toBeSelected();

  // Rex is already lost.
  await user.press(screen.getByTestId(`pet-card-${REX}`));
  expect(
    screen.getByRole('button', { name: 'Mark Rex as found' }),
  ).toBeOnTheScreen();
  expect(screen.queryByTestId(`lost-toggle-${LUNA}`)).not.toBeOnTheScreen();
});

it('without pets offers to add a collar', async () => {
  const { user } = await start([]);
  expect(await screen.findByTestId('devices-empty')).toBeOnTheScreen();
  expect(
    screen.queryByRole('button', { name: 'History' }),
  ).not.toBeOnTheScreen();

  await user.press(screen.getByRole('button', { name: '+ Add Collar' }));
  expect(await screen.findByLabelText('Hardware ID')).toBeOnTheScreen();
});

it('says when the pets could not be loaded, and retries', async () => {
  const { user, fetch } = await start([LUNA_PET], {
    [DEVICES]: reply(500, { error: 'Internal server error' }),
  });
  expect(await screen.findByRole('alert')).toHaveTextContent(
    'Could not load your pets: Internal server error',
  );
  fetch.route(DEVICES, reply(200, { devices: [LUNA_PET.device] }));
  await user.press(screen.getByRole('button', { name: 'Retry' }));
  expect(await screen.findByTestId(`marker-${LUNA}`)).toBeOnTheScreen();
});

it('offline, does not wait for a fix that cannot load', async () => {
  const { services } = createTestServices();
  const { queryClient } = services;
  queryClient.setQueryData(queryKeys.devices, {
    devices: [LUNA_PET.device, REX_PET.device],
  });
  queryClient.setQueryData(queryKeys.latestTelemetry(REX), REX_PET.point);
  onlineManager.setOnline(false);
  await renderWithServices(<RootNavigator />, services);
  await userEvent.press(screen.getByRole('button', { name: /^Map, tab/ }));
  await settleTabs();

  expect(screen.getByTestId(`pet-card-${LUNA}`)).toHaveTextContent(
    /Last fix unavailable/,
  );
  expect(screen.getByTestId(`marker-${REX}`)).toBeOnTheScreen();
  // The camera shows the pets there are.
  expect(camera.animateToRegion).toHaveBeenCalledTimes(1);
  await act(() => onlineManager.setOnline(true));
});
