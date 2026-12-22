/** When the server is asked whether it answers, and what follows from it. */

import NetInfo, { type NetInfoState } from '@react-native-community/netinfo';
import { onlineManager } from '@tanstack/react-query';

import type { FetchResponse } from '../src/api/client';
import { netInfoAdapter, RETRY_MS } from '../src/api/connectivity';
import { reply } from '../test-utils/fetch';
import { createTestServices, TOKEN } from '../test-utils/services';

const HEALTH = 'GET /health';

let stop: (() => void) | undefined;

function setup() {
  const context = createTestServices({
    routes: { [HEALTH]: reply(200, { status: 'ok' }) },
  });
  stop = context.services.connectivity.start();
  return {
    ...context,
    checks: () => context.fetch.requests(HEALTH).length,
    /** Let every request that is under way finish. */
    settle: () => jest.advanceTimersByTimeAsync(0),
  };
}

beforeEach(() => {
  jest.useFakeTimers();
});

afterEach(() => {
  stop?.();
  stop = undefined;
  jest.useRealTimers();
});

it('asks the server when the network changes, and never polls while online', async () => {
  const { network, checks, settle } = setup();
  expect(checks()).toBe(0);
  network.change();
  await settle();
  expect(checks()).toBe(1);
  expect(onlineManager.isOnline()).toBe(true);
  await jest.advanceTimersByTimeAsync(60 * 60_000);
  expect(checks()).toBe(1);
});

it('without an answer it is offline, and asks again until there is one', async () => {
  const { network, fetch, checks, settle } = setup();
  fetch.setOffline(true);
  network.change();
  await settle();
  expect(onlineManager.isOnline()).toBe(false);

  await jest.advanceTimersByTimeAsync(3 * RETRY_MS);
  expect(checks()).toBe(4);
  expect(onlineManager.isOnline()).toBe(false);

  fetch.setOffline(false);
  await jest.advanceTimersByTimeAsync(RETRY_MS);
  expect(onlineManager.isOnline()).toBe(true);
  await jest.advanceTimersByTimeAsync(10 * RETRY_MS);
  expect(checks()).toBe(5);
});

it('a server that does not answer in time is offline', async () => {
  const { network, fetch } = setup();
  fetch.route(HEALTH, (_url, init) => {
    return new Promise((_resolve, reject) => {
      init.signal.addEventListener('abort', () => reject(new Error('Aborted')));
    });
  });
  network.change();
  await jest.advanceTimersByTimeAsync(4_999);
  expect(onlineManager.isOnline()).toBe(true);
  await jest.advanceTimersByTimeAsync(1);
  expect(onlineManager.isOnline()).toBe(false);
});

it('any answer of the server counts, a Wi-Fi sign-in page does not', async () => {
  const { fetch, services } = setup();
  for (const status of [200, 404, 500, 503]) {
    fetch.route(HEALTH, reply(status, { error: 'x' }));
    await expect(services.connectivity.check()).resolves.toBe(true);
  }
  fetch.route(HEALTH, reply(200, '<html>Welcome to Hotel Wi-Fi</html>'));
  await expect(services.connectivity.check()).resolves.toBe(false);
  expect(onlineManager.isOnline()).toBe(false);
});

it('asks again when the network changes before the answer', async () => {
  const { network, fetch, checks, settle } = setup();
  let respond: (response: FetchResponse) => void = () => {};
  fetch.route(HEALTH, [
    () =>
      new Promise<FetchResponse>(resolve => {
        respond = resolve;
      }),
    new TypeError('Network request failed'),
  ]);
  network.change();
  await settle();
  network.change();
  expect(checks()).toBe(1);

  // Sent over the previous network: it says nothing about this one.
  respond(reply(200, { status: 'ok' }));
  await settle();
  expect(checks()).toBe(2);
  expect(onlineManager.isOnline()).toBe(false);
});

it('looks when any request gets no answer, but not on an HTTP error', async () => {
  const { fetch, services, checks, settle } = setup();
  fetch.route('GET /api/v1/auth/me', [
    reply(500, { error: 'Internal server error' }),
    new TypeError('Network request failed'),
  ]);
  await expect(services.api.me()).rejects.toThrow('Internal server error');
  await settle();
  expect(checks()).toBe(0);

  await expect(services.api.me()).rejects.toThrow('Network request failed');
  await settle();
  // Only that request failed: the server does answer.
  expect(checks()).toBe(1);
  expect(onlineManager.isOnline()).toBe(true);
});

it('looks when the live socket drops; one that connects proves the server is there', async () => {
  const { fetch, services, sockets, checks, settle } = setup();
  services.liveSocket.connect(TOKEN);
  sockets.last().accept();
  expect(checks()).toBe(0);

  fetch.setOffline(true);
  sockets.last().fail();
  await settle();
  expect(onlineManager.isOnline()).toBe(false);

  await jest.advanceTimersByTimeAsync(1000);
  sockets.last().accept();
  expect(onlineManager.isOnline()).toBe(true);
  const count = checks();
  await jest.advanceTimersByTimeAsync(10 * RETRY_MS);
  expect(checks()).toBe(count);
});

it('back online, replaces the live socket at once', async () => {
  const { network, fetch, services, sockets, settle } = setup();
  services.liveSocket.connect(TOKEN);
  const old = sockets.last();
  old.accept();
  fetch.setOffline(true);
  network.change();
  await settle();
  // The phone has not noticed yet that this connection is dead.
  expect(old.closedByClient).toBe(false);

  fetch.setOffline(false);
  network.change();
  await settle();
  expect(old.closedByClient).toBe(true);
  expect(sockets.sockets).toHaveLength(2);
  expect(onlineManager.isOnline()).toBe(true);
});

it('stays quiet in the background, and looks when the app is back', async () => {
  const { appState, network, fetch, checks, settle } = setup();
  fetch.setOffline(true);
  network.change();
  await settle();
  appState.change('background');
  const count = checks();
  await jest.advanceTimersByTimeAsync(10 * RETRY_MS);
  expect(checks()).toBe(count);

  fetch.setOffline(false);
  appState.change('active');
  await settle();
  expect(checks()).toBe(count + 1);
  expect(onlineManager.isOnline()).toBe(true);
});

it('does not trust a request the app was suspended during', async () => {
  const { appState, network, fetch, checks, settle } = setup();
  let fail: (error: Error) => void = () => {};
  fetch.route(HEALTH, [
    () =>
      new Promise((_resolve, reject) => {
        fail = reject;
      }),
    reply(200, { status: 'ok' }),
  ]);
  const seen: boolean[] = [];
  const unsubscribe = onlineManager.subscribe(online => seen.push(online));
  network.change();
  await settle();
  appState.change('background');
  appState.change('active');
  fail(new Error('Timed out'));
  await settle();
  expect(checks()).toBe(2);
  expect(seen).toEqual([]);
  unsubscribe();
});

it('stopped, it listens to nothing and no longer holds requests back', async () => {
  const { appState, network, fetch, checks, settle } = setup();
  fetch.setOffline(true);
  network.change();
  await settle();
  expect(onlineManager.isOnline()).toBe(false);

  stop?.();
  expect(onlineManager.isOnline()).toBe(true);
  expect(network.listenerCount).toBe(0);
  expect(appState.listenerCount).toBe(0);
  const count = checks();
  await jest.advanceTimersByTimeAsync(10 * RETRY_MS);
  expect(checks()).toBe(count);
});

describe('netInfoAdapter', () => {
  it('reports the first state and real changes, and never asks Google', () => {
    const addEventListener = jest.mocked(NetInfo.addEventListener);
    const unsubscribe = jest.fn();
    addEventListener.mockReturnValueOnce(unsubscribe);
    const listener = jest.fn();
    const remove = netInfoAdapter.onNetworkChange(listener);

    const [config] = jest.mocked(NetInfo.configure).mock.lastCall ?? [];
    expect(config?.reachabilityShouldRun?.()).toBe(false);

    const report = (type: string, isConnected: boolean, strength = 80) =>
      addEventListener.mock.lastCall?.[0]({
        type,
        isConnected,
        isInternetReachable: false,
        details: { strength },
      } as unknown as NetInfoState);
    report('wifi', true);
    report('wifi', true, 60);
    expect(listener).toHaveBeenCalledTimes(1);
    report('none', false);
    report('cellular', true);
    expect(listener).toHaveBeenCalledTimes(3);

    remove();
    expect(unsubscribe).toHaveBeenCalledTimes(1);
  });
});
