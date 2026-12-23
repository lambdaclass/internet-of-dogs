import React from 'react';
import { act, renderHook, waitFor } from '@testing-library/react-native';
import { QueryClientProvider } from '@tanstack/react-query';

import type { FetchResponse } from '../src/api/client';
import { queryKeys } from '../src/api/queryKeys';
import type { Device, DevicesResponse } from '../src/domain/types';
import { useLostPet } from '../src/hooks/useLostPet';
import { ServicesProvider } from '../src/services';
import { reply, type Reply } from '../test-utils/fetch';
import { device, LUNA, minutesAgo } from '../test-utils/fixtures';
import { spyOnAlert } from '../test-utils/navigation';
import { createTestServices } from '../test-utils/services';

const REPORT = `POST /api/v1/devices/${LUNA}/lost`;
const FOUND = `DELETE /api/v1/devices/${LUNA}/lost`;

const luna = device(LUNA, 'Luna');
const lost: Device = {
  ...luna,
  is_lost: true,
  lost_since: minutesAgo(5),
  lost_expires_at: minutesAgo(-60),
};

afterEach(() => jest.restoreAllMocks());

/** Two components that show the same pet, such as its tile and its card. */
async function start(
  pet: Device,
  routes: Record<string, Reply> = {},
  options?: { inlineErrors: boolean },
) {
  const context = createTestServices({ routes });
  const { queryClient } = context.services;
  queryClient.setQueryData(queryKeys.devices, { devices: [pet] });
  const alerts = spyOnAlert();
  const { result } = await renderHook(
    () => {
      const now = Date.now();
      return {
        tile: useLostPet(pet, now, options),
        card: useLostPet(pet, now, options),
      };
    },
    {
      wrapper: ({ children }: { children: React.ReactNode }) => (
        <ServicesProvider services={context.services}>
          <QueryClientProvider client={queryClient}>
            {children}
          </QueryClientProvider>
        </ServicesProvider>
      ),
    },
  );
  return {
    ...context,
    alerts,
    tile: () => result.current.tile,
    card: () => result.current.card,
    confirm: () => act(async () => alerts.button('Report Lost').onPress?.()),
    cached: () =>
      queryClient.getQueryData<DevicesResponse>(queryKeys.devices)?.devices[0],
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

it('asks first, then reports the pet lost for 24 hours', async () => {
  const { tile, alerts, fetch, confirm, cached } = await start(luna, {
    [REPORT]: reply(200, lost),
  });
  expect(tile().isLost).toBe(false);

  await act(() => tile().confirmReportLost());
  expect(alerts.alert).toHaveBeenCalledWith(
    'Report Luna as lost?',
    "For the next 24 hours, anyone will see Luna's exact location on the public Lost & Found map, even without an account, so they can help find it. Its collar switches to Live tracking. You can mark Luna as found at any time.",
    expect.anything(),
  );
  expect(alerts.button('Cancel')).toEqual({ text: 'Cancel', style: 'cancel' });
  expect(fetch.requests(REPORT)).toHaveLength(0);

  await confirm();
  expect(fetch.requests(REPORT)[0]?.json).toEqual({ ttl_hours: 24 });
  await waitFor(() => expect(cached()?.is_lost).toBe(true));
  expect(tile().pending).toBe(false);
});

it('reports it for as long as the caller says', async () => {
  const { tile, alerts, fetch, confirm } = await start(luna, {
    [REPORT]: reply(200, lost),
  });
  await act(() => tile().confirmReportLost(72));
  expect(alerts.alert.mock.lastCall?.[1]).toMatch(/^For the next 72 hours/);
  await confirm();
  expect(fetch.requests(REPORT)[0]?.json).toEqual({ ttl_hours: 72 });
});

it('warns that a private pet stays hidden', async () => {
  const { tile, alerts } = await start({ ...luna, map_visibility: 'private' });
  await act(() => tile().confirmReportLost());
  expect(alerts.alert.mock.lastCall?.[1]).toMatch(
    /^Luna's sharing is Private, so it will not appear on any public map/,
  );
});

it('marks the pet as found without asking', async () => {
  const { tile, alerts, fetch, cached } = await start(lost, {
    [FOUND]: reply(200, luna),
  });
  expect(tile().isLost).toBe(true);
  await act(() => tile().markFound());
  await waitFor(() => expect(cached()?.is_lost).toBe(false));
  expect(fetch.requests(FOUND)).toHaveLength(1);
  expect(alerts.alert).not.toHaveBeenCalled();
});

it('an expired report no longer counts', async () => {
  const { tile } = await start({ ...lost, lost_expires_at: minutesAgo(1) });
  expect(tile().isLost).toBe(false);
});

it('sends one change at a time, and every screen shows it', async () => {
  const report = pending();
  const { tile, card, confirm, fetch } = await start(luna, {
    [REPORT]: report.route,
    [FOUND]: reply(200, luna),
  });
  expect(card()).toMatchObject({ pending: false, reporting: false });
  await act(() => tile().confirmReportLost());
  await confirm();
  await waitFor(() =>
    expect(card()).toMatchObject({ pending: true, reporting: true }),
  );
  expect(tile()).toMatchObject({ pending: true, reporting: true });

  await act(() => card().markFound());
  // The same dialog, pressed twice.
  await confirm();
  expect(fetch.requests(FOUND)).toHaveLength(0);
  expect(fetch.requests(REPORT)).toHaveLength(1);

  await report.respond(reply(200, lost));
  await waitFor(() => expect(card().pending).toBe(false));

  const found = pending();
  fetch.route(FOUND, found.route);
  await act(() => card().markFound());
  await waitFor(() =>
    expect(tile()).toMatchObject({ pending: true, reporting: false }),
  );
  await found.respond(reply(200, luna));
  await waitFor(() => expect(tile().pending).toBe(false));
});

describe('a failure', () => {
  const routes = {
    [REPORT]: new TypeError('Network request failed'),
    [FOUND]: reply(500, { error: 'Internal server error' }),
  };

  it('is said in a dialog', async () => {
    const { tile, alerts, confirm } = await start(lost, routes);
    await act(() => tile().confirmReportLost());
    await confirm();
    await waitFor(() =>
      expect(alerts.alert).toHaveBeenLastCalledWith(
        'Could not report Luna as lost',
        expect.stringMatching(/^Could not reach the server/),
      ),
    );
    await act(() => tile().markFound());
    await waitFor(() =>
      expect(alerts.alert).toHaveBeenLastCalledWith(
        'Could not mark Luna as found',
        'Internal server error',
      ),
    );
    expect(tile()).toMatchObject({ error: null, pending: false });
  });

  it('is left to a caller that shows it, and only there', async () => {
    const { tile, card, alerts } = await start(lost, routes, {
      inlineErrors: true,
    });
    await act(() => tile().markFound());
    await waitFor(() =>
      expect(tile().error).toBe(
        'Could not mark Luna as found: Internal server error',
      ),
    );
    expect(card().error).toBeNull();
    expect(alerts.alert).not.toHaveBeenCalled();
  });
});
