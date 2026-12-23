/** The pets screen, the first one, inside the real navigator. */

import React from 'react';
import {
  act,
  screen,
  userEvent,
  waitFor,
  within,
} from '@testing-library/react-native';

import type { FetchResponse } from '../src/api/client';
import { queryKeys } from '../src/api/queryKeys';
import { syncQueryCache } from '../src/api/wsCacheSync';
import type {
  Device,
  DevicesResponse,
  TelemetryPoint,
} from '../src/domain/types';
import { RootNavigator } from '../src/navigation/RootNavigator';
import { reply, type Reply } from '../test-utils/fetch';
import {
  device,
  deviceConfig,
  fix,
  LUNA,
  minutesAgo,
  REX,
} from '../test-utils/fixtures';
import { spyOnAlert } from '../test-utils/navigation';
import {
  applyToCache,
  renderWithServices,
  settleTabs,
} from '../test-utils/render';
import { createTestServices, TOKEN } from '../test-utils/services';

const DEVICES = 'GET /api/v1/devices';
const FAVORITE = `PATCH /api/v1/devices/${REX}/favorite`;
const RING = `POST /api/v1/devices/${LUNA}/ring`;
const REPORT_LOST = `POST /api/v1/devices/${LUNA}/lost`;
const CLEAR_LOST = `DELETE /api/v1/devices/${LUNA}/lost`;

const luna = device(LUNA, 'Luna');
const rex = device(REX, 'Rex', {
  battery_tier: 'low',
  config: deviceConfig(REX, { tracking_mode: 'eco' }),
});
const lunaFix = fix(LUNA);
const rexFix = fix(REX, { battery_pct: 15, recorded_at: minutesAgo(90) });

afterEach(() => {
  jest.restoreAllMocks();
  jest.useRealTimers();
});

const list = (...devices: Device[]) => reply(200, { devices });
const latest = (telemetry: TelemetryPoint) => reply(200, { telemetry });

async function start(
  devices: Device[] = [luna, rex],
  routes: Record<string, Reply | Reply[]> = {},
) {
  const context = createTestServices({
    routes: {
      [DEVICES]: list(...devices),
      [`GET /api/v1/devices/${LUNA}/latest`]: latest(lunaFix),
      [`GET /api/v1/devices/${REX}/latest`]: latest(rexFix),
      ...routes,
    },
  });
  const alerts = spyOnAlert();
  const { queryClient, liveSocket } = context.services;
  syncQueryCache(liveSocket, queryClient);
  liveSocket.connect(TOKEN);
  await renderWithServices(<RootNavigator />, context.services);
  await settleTabs();
  return {
    ...context,
    alerts,
    user: userEvent.setup(),
    receive: (frame: unknown) =>
      applyToCache(() => context.sockets.last().receive(frame)),
    cached: () =>
      queryClient.getQueryData<DevicesResponse>(queryKeys.devices)?.devices,
  };
}

/** A route that answers when told to. */
function pending() {
  let respond: (response: FetchResponse) => void = () => {};
  return {
    route: () =>
      new Promise<FetchResponse>(resolve => {
        respond = resolve;
      }),
    respond: (response: FetchResponse) => act(async () => respond(response)),
  };
}

const button = (name: string | RegExp) => screen.getByRole('button', { name });
const petsIn = (section: string) => {
  const found = screen.queryByTestId(section);
  return found === null
    ? null
    : within(found)
        .getAllByTestId(/^pet-tile-/)
        .map(({ props }) => props.testID.replace('pet-tile-', ''));
};

const ringReply = (cooldown_seconds = 15) => {
  const ring_requested_at = new Date().toISOString();
  return reply(202, {
    device: { ...luna, ring_requested_at },
    ring_requested_at,
    delivery: 'queued',
    cooldown_seconds,
  });
};

describe('the pets', () => {
  it('shows each one with its status, battery and last fix', async () => {
    const lost = {
      ...rex,
      is_lost: true,
      lost_expires_at: new Date(Date.now() + 3600_000).toISOString(),
    };
    await start([luna, lost]);
    await waitFor(() =>
      expect(screen.getByTestId(`pet-tile-${REX}`)).toHaveTextContent(
        /^Rex.*LOST.*Offline · Eco.*Low battery 15 %.*Last fix 2 h ago$/,
      ),
    );
    expect(screen.getByTestId(`pet-tile-${LUNA}`)).toHaveTextContent(
      /^Luna.*Online · Normal.*Battery 82 %.*Last fix just now$/,
    );
    expect(screen.getByTestId(`pet-tile-${LUNA}`)).not.toHaveTextContent(
      /LOST/,
    );
    // Without favorites there is one section.
    expect(screen.getByText('All Pets')).toBeOnTheScreen();
    expect(petsIn('favorites-section')).toBeNull();
    expect(petsIn('pets-section')).toEqual([LUNA, REX]);
  });

  it('says when a collar has not sent a fix yet', async () => {
    await start([luna], {
      [`GET /api/v1/devices/${LUNA}/latest`]: reply(404, {
        error: 'No telemetry found for device',
      }),
    });
    expect(await screen.findByText('No fix yet')).toBeOnTheScreen();
    expect(screen.getByText('Battery —')).toBeOnTheScreen();
  });

  it('opens the details of the pet that is pressed', async () => {
    const { user } = await start();
    await user.press(await screen.findByTestId(`pet-tile-${REX}`));
    expect(await screen.findByText('hw-rex')).toBeOnTheScreen();
  });

  it('shows a pet on the live map, and its history from the details', async () => {
    const { user, services } = await start();
    await user.press(
      await screen.findByRole('button', { name: 'View Rex on the map' }),
    );
    expect(await screen.findByTestId(`pet-card-${REX}`)).toBeSelected();

    await user.press(button(/^Pets, tab/));
    await user.press(await screen.findByTestId(`pet-tile-${LUNA}`));
    await screen.findByText('hw-luna');
    await user.press(button('History'));
    expect(await screen.findByTestId('history-sheet')).toBeOnTheScreen();
    expect(screen.queryByText('hw-luna')).not.toBeOnTheScreen();
    expect(services.mapStore.getState()).toMatchObject({
      selectedDeviceId: LUNA,
      mapMode: 'history',
    });

    // "View Map" is the live one.
    await user.press(button(/^Pets, tab/));
    await user.press(screen.getByTestId('view-map'));
    expect(await screen.findByTestId('follow-toggle')).toBeOnTheScreen();
    expect(screen.queryByTestId('history-sheet')).not.toBeOnTheScreen();
    await settleTabs();
  });
});

describe('the header', () => {
  it('says how many pets are online, or else lost', async () => {
    const { receive } = await start();
    expect(
      await screen.findByRole('button', { name: 'View Map, 1 online' }),
    ).toBeOnTheScreen();
    await receive({
      type: 'device_updated',
      device: { ...rex, is_lost: true },
    });
    expect(button('View Map, 1 lost')).toBeOnTheScreen();
  });

  it('has no badge while no pet is online', async () => {
    await start([rex]);
    await screen.findByText(/^Last fix 2 h ago/);
    expect(button('View Map')).toBeOnTheScreen();
  });

  it('View Map leaves the map as it was', async () => {
    const { user, services } = await start();
    await act(() => services.mapStore.getState().setFollowMode(false));
    await user.press(screen.getByTestId('view-map'));
    await settleTabs();
    expect(screen.getByTestId('map')).toBeOnTheScreen();
    expect(services.mapStore.getState().followMode).toBe(false);
  });

  it('adds a pet', async () => {
    const { user } = await start();
    await user.press(button('+ Add Pet'));
    expect(await screen.findByLabelText('Hardware ID')).toBeOnTheScreen();
  });
});

describe('without pets', () => {
  it('offers to add one', async () => {
    const { user } = await start([]);
    const empty = within(await screen.findByTestId('pets-empty'));
    expect(empty.getByText('No pets yet')).toBeOnTheScreen();
    expect(screen.queryByText('All Pets')).not.toBeOnTheScreen();
    await user.press(empty.getByRole('button', { name: '+ Add Pet' }));
    expect(await screen.findByLabelText('Hardware ID')).toBeOnTheScreen();
  });

  it('offers the community map', async () => {
    const { user } = await start([]);
    await user.press(
      await screen.findByRole('button', { name: 'View Community Map' }),
    );
    await settleTabs();
    expect(screen.getByTestId('community-map')).toBeOnTheScreen();
  });

  it('says when they could not be loaded, and retries', async () => {
    const { user, fetch } = await start([], {
      [DEVICES]: reply(500, { error: 'Internal server error' }),
    });
    expect(await screen.findByTestId('pets-error')).toHaveTextContent(
      'Could not load your pets: Internal server error',
    );
    expect(screen.queryByTestId('pets-empty')).not.toBeOnTheScreen();
    fetch.route(DEVICES, list(luna));
    await user.press(button('Retry'));
    expect(await screen.findByTestId(`pet-tile-${LUNA}`)).toBeOnTheScreen();
  });
});

describe('favorites', () => {
  it('are listed first, and only there', async () => {
    // The API's order; within a section the newest pet is first.
    const milo = device('00000000-0000-4000-8000-000000000001', 'Milo', {
      created_at: '2026-12-02T10:00:00Z',
    });
    await start([{ ...rex, is_favorite: true }, luna, milo]);
    expect(await screen.findByText('Favorites')).toBeOnTheScreen();
    expect(screen.getByText('Other Pets')).toBeOnTheScreen();
    expect(petsIn('favorites-section')).toEqual([REX]);
    expect(petsIn('pets-section')).toEqual([milo.id, LUNA]);
  });

  it('move at once, before the server answers, and stay', async () => {
    const save = pending();
    const { user, fetch, cached } = await start(undefined, {
      [FAVORITE]: save.route,
    });
    await user.press(
      await screen.findByRole('button', { name: 'Favorite Rex' }),
    );
    await waitFor(() => expect(petsIn('favorites-section')).toEqual([REX]));
    expect(petsIn('pets-section')).toEqual([LUNA]);
    expect(cached()?.find(({ id }) => id === REX)?.is_favorite).toBe(true);
    expect(fetch.requests(FAVORITE)[0]?.json).toEqual({ is_favorite: true });

    // One change at a time.
    await user.press(button('Remove Rex from favorites'));
    expect(fetch.requests(FAVORITE)).toHaveLength(1);

    await save.respond(reply(200, { ...rex, is_favorite: true }));
    expect(button('Remove Rex from favorites')).toBeSelected();
    // From the reply, without another request.
    expect(fetch.requests(DEVICES)).toHaveLength(1);

    fetch.route(FAVORITE, reply(200, { ...rex, is_favorite: false }));
    await user.press(button('Remove Rex from favorites'));
    await waitFor(() => expect(petsIn('favorites-section')).toBeNull());
    expect(fetch.requests(FAVORITE)[1]?.json).toEqual({ is_favorite: false });
  });

  it('go back when the change fails, and says why', async () => {
    const save = pending();
    const { user, alerts, fetch } = await start(undefined, {
      [FAVORITE]: save.route,
    });
    await user.press(
      await screen.findByRole('button', { name: 'Favorite Rex' }),
    );
    await waitFor(() => expect(petsIn('favorites-section')).toEqual([REX]));
    const refetch = pending();
    fetch.route(DEVICES, refetch.route);
    await save.respond(reply(500, { error: 'Internal server error' }));

    // Without waiting for the list, which is asked for again below.
    await waitFor(() => expect(petsIn('favorites-section')).toBeNull());
    expect(alerts.alert).toHaveBeenCalledTimes(1);
    expect(alerts.alert).toHaveBeenCalledWith(
      'Could not add Rex to favorites',
      'Internal server error',
    );
    // It may have been saved all the same.
    await waitFor(() => expect(fetch.requests(DEVICES)).toHaveLength(2));
    await refetch.respond(list({ ...rex, is_favorite: true }, luna));
    await waitFor(() => expect(petsIn('favorites-section')).toEqual([REX]));
  });

  it('survive a list that was on its way', async () => {
    const save = pending();
    const { user, fetch, services, cached } = await start(undefined, {
      [FAVORITE]: save.route,
    });
    await screen.findByTestId(`pet-tile-${REX}`);
    // Asked for before the change, answered while it is being saved.
    const slow = pending();
    fetch.route(DEVICES, [
      slow.route,
      list({ ...rex, is_favorite: true }, luna),
    ]);
    await act(async () => {
      services.queryClient.invalidateQueries({
        queryKey: queryKeys.devices,
        exact: true,
      });
    });
    await user.press(button('Favorite Rex'));
    await waitFor(() => expect(petsIn('favorites-section')).toEqual([REX]));
    await slow.respond(list(luna, rex));
    await applyToCache(() => {});
    expect(petsIn('favorites-section')).toEqual([REX]);
    expect(cached()?.find(({ id }) => id === REX)?.is_favorite).toBe(true);

    // The interrupted request is repeated once it is saved.
    expect(fetch.requests(DEVICES)).toHaveLength(2);
    await save.respond(reply(200, { ...rex, is_favorite: true }));
    await waitFor(() => expect(fetch.requests(DEVICES)).toHaveLength(3));
    expect(cached()?.[0]?.id).toBe(REX);
  });

  it('follow a change made elsewhere', async () => {
    const { receive } = await start();
    await screen.findByTestId(`pet-tile-${REX}`);
    await receive({
      type: 'device_updated',
      device: { ...rex, is_favorite: true },
    });
    expect(petsIn('favorites-section')).toEqual([REX]);
  });
});

describe('ring', () => {
  const ringLuna = () => button("Request a ring on Luna's collar");
  const queued = () => button('Ring request for Luna queued');

  it('sends the request, then counts down until the next one', async () => {
    const answer = pending();
    const { user, fetch, cached } = await start(undefined, {
      [RING]: answer.route,
    });
    await screen.findByTestId(`pet-tile-${LUNA}`);
    jest.useFakeTimers();
    expect(within(ringLuna()).getByText('Ring')).toBeOnTheScreen();
    await user.press(ringLuna());
    expect(await screen.findByText('Sending…')).toBeOnTheScreen();
    expect(ringLuna()).toBeDisabled();

    await answer.respond(ringReply());
    expect(await screen.findByText(/^Queued \(1[45]s\)$/)).toBeOnTheScreen();
    expect(queued()).toBeDisabled();
    expect(
      screen.getByText(
        "Ring requested — queued for the collar's next check-in. Collars do not play a sound yet.",
      ),
    ).toBeOnTheScreen();
    expect(cached()?.[0]?.ring_requested_at).toEqual(expect.any(String));
    expect(fetch.requests(RING)).toHaveLength(1);
    expect(fetch.requests(RING)[0]?.body).toBeUndefined();

    await act(() => jest.advanceTimersByTime(6000));
    expect(within(queued()).getByText(/^Queued \([89]s\)$/)).toBeOnTheScreen();
    await act(() => jest.advanceTimersByTime(9000));
    expect(ringLuna()).toBeEnabled();
    expect(screen.queryByText(/^Ring requested/)).not.toBeOnTheScreen();
  });

  it('waits as long as the server says when it was asked too soon', async () => {
    const { user, alerts } = await start(undefined, {
      [RING]: reply(
        429,
        { error: 'Collar was rung recently; wait 9s before ringing again' },
        { 'retry-after': '9' },
      ),
    });
    await screen.findByTestId(`pet-tile-${LUNA}`);
    await user.press(ringLuna());
    expect(await screen.findByText(/^Queued \([89]s\)$/)).toBeOnTheScreen();
    expect(
      screen.getByText(/^A ring was already requested for Luna\./),
    ).toBeOnTheScreen();
    expect(alerts.alert).not.toHaveBeenCalled();
  });

  it('counts down even if the clock of the phone is wrong', async () => {
    const ring_requested_at = minutesAgo(-10);
    const { user } = await start(undefined, {
      [RING]: reply(202, {
        device: { ...luna, ring_requested_at },
        ring_requested_at,
        delivery: 'queued',
        cooldown_seconds: 15,
      }),
    });
    await screen.findByTestId(`pet-tile-${LUNA}`);
    await user.press(ringLuna());
    expect(await screen.findByText(/^Queued \(1[45]s\)$/)).toBeOnTheScreen();
  });

  it('says when the request failed, and can be repeated', async () => {
    const { user, alerts } = await start(undefined, {
      [RING]: new TypeError('Network request failed'),
    });
    await screen.findByTestId(`pet-tile-${LUNA}`);
    await user.press(ringLuna());
    await waitFor(() =>
      expect(alerts.alert).toHaveBeenCalledWith(
        'Could not request a ring for Luna',
        expect.stringMatching(/^Could not reach the server/),
      ),
    );
    await waitFor(() => expect(ringLuna()).toBeEnabled());
  });

  it('leaves an expired session to the sign-in screen', async () => {
    const { user, alerts, fetch } = await start(undefined, {
      [RING]: reply(401, { error: 'Authentication required' }),
    });
    await screen.findByTestId(`pet-tile-${LUNA}`);
    await user.press(ringLuna());
    await waitFor(() => expect(fetch.requests(RING)).toHaveLength(1));
    await waitFor(() => expect(ringLuna()).toBeEnabled());
    expect(alerts.alert).not.toHaveBeenCalled();
  });

  it('shows a request made elsewhere', async () => {
    const { receive } = await start();
    await screen.findByTestId(`pet-tile-${LUNA}`);
    await receive({
      type: 'device_updated',
      device: { ...luna, ring_requested_at: new Date().toISOString() },
    });
    expect(queued()).toBeDisabled();
  });
});

describe('reporting a pet lost', () => {
  const lostLuna: Device = {
    ...luna,
    is_lost: true,
    lost_since: minutesAgo(0),
    lost_expires_at: minutesAgo(-24 * 60),
  };

  it('is one press and a confirmation away, and so is finding it', async () => {
    const { user, alerts, fetch } = await start([luna, rex], {
      [REPORT_LOST]: reply(200, lostLuna),
      [CLEAR_LOST]: reply(200, luna),
    });
    await user.press(
      await screen.findByRole('button', { name: 'Report Luna as lost' }),
    );
    expect(alerts.alert).toHaveBeenCalledWith(
      'Report Luna as lost?',
      expect.stringMatching(/^For the next 24 hours/),
      expect.anything(),
    );
    expect(fetch.requests(REPORT_LOST)).toHaveLength(0);

    await act(async () => alerts.button('Report Lost').onPress?.());
    const found = await screen.findByRole('button', {
      name: 'Mark Luna as found',
    });
    expect(found).toHaveTextContent('Mark as found');
    expect(fetch.requests(REPORT_LOST)[0]?.json).toEqual({ ttl_hours: 24 });
    expect(screen.getByTestId(`pet-tile-${LUNA}`)).toHaveTextContent(/LOST/);
    expect(button('Report Rex as lost')).toBeOnTheScreen();

    await user.press(found);
    expect(
      await screen.findByRole('button', { name: 'Report Luna as lost' }),
    ).toHaveTextContent('Report lost');
    expect(fetch.requests(CLEAR_LOST)).toHaveLength(1);
    // The tile was not opened by any of it.
    expect(screen.queryByText('hw-luna')).not.toBeOnTheScreen();
  });

  it('is disabled while it is sent, for that pet only', async () => {
    const answer = pending();
    const { user } = await start([lostLuna, rex], {
      [CLEAR_LOST]: answer.route,
    });
    await user.press(
      await screen.findByRole('button', { name: 'Mark Luna as found' }),
    );
    expect(button('Mark Luna as found')).toBeDisabled();
    expect(button('Report Rex as lost')).toBeEnabled();
    await answer.respond(reply(200, luna));
    expect(
      await screen.findByRole('button', { name: 'Report Luna as lost' }),
    ).toBeEnabled();
  });

  it('says why it failed, and can be repeated', async () => {
    const { user, alerts } = await start([lostLuna], {
      [CLEAR_LOST]: reply(500, { error: 'Internal server error' }),
    });
    await user.press(
      await screen.findByRole('button', { name: 'Mark Luna as found' }),
    );
    await waitFor(() =>
      expect(alerts.alert).toHaveBeenCalledWith(
        'Could not mark Luna as found',
        'Internal server error',
      ),
    );
    expect(button('Mark Luna as found')).toBeEnabled();
  });

  it('leaves an expired session to the sign-in screen', async () => {
    const { user, alerts, fetch } = await start([lostLuna], {
      [CLEAR_LOST]: reply(401, { error: 'Authentication required' }),
    });
    await user.press(
      await screen.findByRole('button', { name: 'Mark Luna as found' }),
    );
    await waitFor(() => expect(fetch.requests(CLEAR_LOST)).toHaveLength(1));
    await waitFor(() => expect(button('Mark Luna as found')).toBeEnabled());
    expect(alerts.alert).not.toHaveBeenCalled();
  });
});
