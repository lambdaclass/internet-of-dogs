/**
 * The banner, and the whole app without a connection: what it shows, what it
 * does not send, and how it catches up once back online.
 */

import React from 'react';
import {
  act,
  render,
  screen,
  userEvent,
  waitFor,
} from '@testing-library/react-native';
import { onlineManager } from '@tanstack/react-query';

import App from '../App';
import { queryKeys } from '../src/api/queryKeys';
import { OfflineBanner } from '../src/components/common/OfflineBanner';
import { reply, type Reply } from '../test-utils/fetch';
import { alert, device, fix, LUNA, REX } from '../test-utils/fixtures';
import {
  applyToCache,
  findAlertsBadge,
  renderWithServices,
  settleTabs,
} from '../test-utils/render';
import {
  createTestServices,
  MemoryCacheStorage,
  OTHER_TOKEN,
  OWNER,
  TOKEN,
} from '../test-utils/services';

const ME = 'GET /api/v1/auth/me';
const DEVICES = 'GET /api/v1/devices';
const LATEST = `GET /api/v1/devices/${LUNA}/latest`;
const ACK = `POST /api/v1/devices/${LUNA}/alerts/a1/ack`;

const routes: Record<string, Reply> = {
  'GET /health': reply(200, { status: 'ok' }),
  [ME]: reply(200, { owner: OWNER, demo_mode: false }),
  [DEVICES]: reply(200, { devices: [device(LUNA, 'Luna')] }),
  [LATEST]: reply(200, { telemetry: fix(LUNA) }),
  [`GET /api/v1/devices/${LUNA}/alerts`]: reply(200, {
    device_id: LUNA,
    alerts: [alert('a1', LUNA)],
  }),
  'GET /api/v1/auth/providers': reply(200, {
    providers: ['google'],
    demo_mode: false,
    dev_auth_enabled: false,
  }),
};

const banner = () => screen.queryByTestId('offline-banner');

describe('the banner', () => {
  afterEach(() => act(() => onlineManager.setOnline(true)));

  it('shows only while offline', async () => {
    const { services } = createTestServices({ routes });
    await renderWithServices(<OfflineBanner />, services);
    expect(banner()).not.toBeOnTheScreen();

    await act(() => onlineManager.setOnline(false));
    // Nothing was loaded before.
    expect(banner()).toHaveTextContent(
      'You are offline. Your pets will load once you are back online.',
    );
    await act(() => onlineManager.setOnline(true));
    expect(banner()).not.toBeOnTheScreen();
  });

  it('says that what is on screen is the last data loaded', async () => {
    const { services } = createTestServices({ routes });
    await services.queryClient.prefetchQuery({
      queryKey: ['devices'],
      queryFn: services.api.listDevices,
    });
    await renderWithServices(<OfflineBanner />, services);
    await act(() => onlineManager.setOnline(false));
    expect(banner()).toHaveTextContent(
      'You are offline. Showing the last data loaded.',
    );
  });
});

describe('the app', () => {
  async function start({
    offline = false,
    token = TOKEN,
    cacheStorage = new MemoryCacheStorage(),
  }: {
    offline?: boolean;
    token?: string | null;
    cacheStorage?: MemoryCacheStorage;
  } = {}) {
    const context = createTestServices({
      storedToken: token,
      cacheStorage,
      routes,
    });
    const { fetch, network, storage } = context;
    const setOffline = (value: boolean) =>
      act(async () => {
        fetch.setOffline(value);
        network.change();
      });
    fetch.setOffline(offline);
    // The session is read once `render` is over: restored just as its `act`
    // ends, it would update the app outside of any.
    let allowReading: () => void = () => {};
    const readable = new Promise<void>(resolve => {
      allowReading = resolve;
    });
    storage.loadToken.mockImplementationOnce(async () => {
      await readable;
      return token;
    });
    const { unmount } = await render(<App services={context.services} />);
    await applyToCache(allowReading);
    await settleTabs();
    if (offline) {
      await setOffline(true);
    }
    const user = userEvent.setup();
    return {
      ...context,
      user,
      unmount,
      setOffline,
      openTab: async (name: RegExp) => {
        await user.press(await screen.findByRole('button', { name }));
        await settleTabs();
      },
    };
  }

  it('keeps the last data on every screen, under the banner', async () => {
    const { setOffline, openTab, user } = await start();
    expect(await screen.findByTestId(`pet-tile-${LUNA}`)).toBeOnTheScreen();
    await openTab(/^Map/);
    await screen.findByTestId(`marker-${LUNA}`);
    await findAlertsBadge();
    await setOffline(true);

    expect(await screen.findByTestId('offline-banner')).toHaveTextContent(
      'You are offline. Showing the last data loaded.',
    );
    expect(screen.getByTestId(`marker-${LUNA}`)).toBeOnTheScreen();
    await openTab(/^Alerts/);
    expect(await screen.findByTestId('alert-a1')).toBeOnTheScreen();
    expect(screen.queryByRole('alert')).not.toBeOnTheScreen();
    expect(banner()).toBeOnTheScreen();

    await openTab(/^Map/);
    await user.press(screen.getByRole('button', { name: 'Details' }));
    expect(await screen.findByText('hw-luna')).toBeOnTheScreen();
    expect(banner()).toBeOnTheScreen();
  });

  it('back online: refetches what is stale and reconnects the socket', async () => {
    const { setOffline, fetch, sockets } = await start();
    await screen.findByTestId(`pet-tile-${LUNA}`);
    await act(() => sockets.last().accept());
    await setOffline(true);
    await screen.findByTestId('offline-banner');
    const requests = fetch.requests(DEVICES).length;
    const connections = sockets.sockets.length;
    fetch.route(
      DEVICES,
      reply(200, { devices: [device(REX, 'Rex'), device(LUNA, 'Luna')] }),
    );

    await setOffline(false);
    expect(await screen.findByText('Rex')).toBeOnTheScreen();
    expect(banner()).not.toBeOnTheScreen();
    expect(fetch.requests(DEVICES).length).toBeGreaterThan(requests);
    expect(sockets.sockets).toHaveLength(connections + 1);
  });

  it('a change made offline fails at once, and is not sent later', async () => {
    const { setOffline, openTab, user, fetch } = await start();
    await findAlertsBadge();
    await setOffline(true);
    await openTab(/^Alerts/);
    await user.press(await screen.findByTestId('ack-a1'));
    expect(await screen.findByRole('alert')).toHaveTextContent(
      /^Could not acknowledge the alert: Could not reach the server/,
    );
    expect(screen.getByTestId('ack-a1')).toBeEnabled();
    expect(fetch.requests(ACK)).toHaveLength(1);

    await setOffline(false);
    await waitFor(() => expect(banner()).not.toBeOnTheScreen());
    expect(fetch.requests(ACK)).toHaveLength(1);
  });

  it('started offline: every screen says so instead of loading forever', async () => {
    const { openTab, setOffline } = await start({ offline: true });
    expect(await screen.findByTestId('pets-error')).toHaveTextContent(
      /You are offline/,
    );
    expect(banner()).toHaveTextContent(/^You are offline\. Your pets will/);
    for (const [tab, testID] of [
      [/^Alerts/, 'alerts-error'],
      [/^Community/, 'community-error'],
      [/^Settings/, 'session-error'],
    ] as const) {
      await openTab(tab);
      expect(await screen.findByTestId(testID)).toHaveTextContent(
        /You are offline/,
      );
    }

    // And everything loads by itself, the account included.
    await setOffline(false);
    expect(await screen.findByText(OWNER.display_name)).toBeOnTheScreen();
    expect(screen.queryByTestId('session-error')).not.toBeOnTheScreen();
    await openTab(/^Map/);
    expect(await screen.findByTestId(`marker-${LUNA}`)).toBeOnTheScreen();
    expect(screen.queryByTestId('pets-error')).not.toBeOnTheScreen();
  });

  describe('started again without a connection', () => {
    const contents = (cacheStorage: MemoryCacheStorage) =>
      [...cacheStorage.items.values()].join();

    /** The app was used, with everything loaded, and closed. */
    async function usedBefore() {
      const { unmount, cacheStorage } = await start();
      await screen.findByTestId(`pet-tile-${LUNA}`);
      await findAlertsBadge();
      await waitFor(
        () => {
          expect(contents(cacheStorage)).toContain('"latitude":-34.6037');
          expect(contents(cacheStorage)).toContain('"a1"');
        },
        { timeout: 3_000 },
      );
      await unmount();
      return cacheStorage;
    }

    it('shows the last known pets, their positions and alerts', async () => {
      const cacheStorage = await usedBefore();
      const { fetch, openTab, setOffline } = await start({
        offline: true,
        cacheStorage,
      });

      expect(await screen.findByTestId(`pet-tile-${LUNA}`)).toHaveTextContent(
        /^Luna/,
      );
      expect(banner()).toHaveTextContent(
        'You are offline. Showing the last data loaded.',
      );
      expect(screen.queryByTestId('pets-error')).not.toBeOnTheScreen();
      await openTab(/^Map/);
      expect(screen.getByTestId(`marker-${LUNA}`)).toBeOnTheScreen();
      await openTab(/^Alerts/);
      expect(screen.getByTestId('alert-a1')).toBeOnTheScreen();

      // Back online it is only a start: everything is fetched again.
      fetch.route(DEVICES, reply(200, { devices: [device(LUNA, 'Lunita')] }));
      await setOffline(false);
      await openTab(/^Pets/);
      expect(await screen.findByText('Lunita')).toBeOnTheScreen();
    });

    it('a slow read does not bring them back after the session is gone', async () => {
      const cacheStorage = await usedBefore();
      const saved = [...cacheStorage.items.values()][0] ?? null;
      let finishReading: () => void = () => {};
      cacheStorage.getItem.mockImplementationOnce(
        () =>
          new Promise(resolve => {
            finishReading = () => resolve(saved);
          }),
      );
      const { services } = await start({ token: null, cacheStorage });
      await act(async () => finishReading());

      expect(
        await screen.findByRole('button', { name: 'Continue with Google' }),
      ).toBeOnTheScreen();
      expect(
        services.queryClient.getQueryData(queryKeys.devices),
      ).toBeUndefined();
      expect(cacheStorage.items.size).toBe(0);
    });

    it('without the session, does not show them to anybody', async () => {
      const cacheStorage = await usedBefore();
      const first = await start({ offline: true, token: null, cacheStorage });
      expect(await screen.findByTestId('providers-error')).toBeOnTheScreen();
      expect(cacheStorage.items.size).toBe(0);
      await first.unmount();

      // Another owner, still offline.
      await start({ offline: true, token: OTHER_TOKEN, cacheStorage });
      expect(await screen.findByTestId('pets-error')).toBeOnTheScreen();
      expect(screen.queryByText('Luna')).not.toBeOnTheScreen();
    });
  });

  it('says so for a route and for a pet that had not loaded', async () => {
    const { fetch, setOffline, user, openTab } = await start();
    fetch.route(LATEST, reply(500, { error: 'Internal server error' }));
    await openTab(/^Map/);
    await screen.findByText('Luna');
    await setOffline(true);
    await user.press(screen.getByRole('button', { name: 'History' }));
    expect(await screen.findByTestId('history-error')).toHaveTextContent(
      'Could not load the route: You are offline. It will load once you are back online.',
    );
  });

  it('signed out: the sign-in options load once back online', async () => {
    const { setOffline } = await start({ offline: true, token: null });
    expect(await screen.findByTestId('providers-error')).toHaveTextContent(
      /You are offline/,
    );
    // Only the signed-in app has data to explain.
    expect(banner()).not.toBeOnTheScreen();
    await setOffline(false);
    expect(
      await screen.findByRole('button', { name: 'Continue with Google' }),
    ).toBeOnTheScreen();
  });

  it('pulling the alerts down offline does not spin forever', async () => {
    const { setOffline, openTab } = await start();
    await findAlertsBadge();
    await setOffline(true);
    await openTab(/^Alerts/);
    const list = await screen.findByTestId('alerts-list');
    await act(async () => list.props.onRefresh());
    await waitFor(() =>
      expect(screen.getByTestId('alerts-list')).toHaveProp('refreshing', false),
    );
  });
});
