import { createApiClient, type FetchResponse } from '../src/api/client';
import { createApi } from '../src/api/endpoints';
import {
  createExpoPushAdapter,
  type ExpoNotifications,
} from '../src/api/expoPushAdapter';
import {
  createPushNotifications,
  parseTappedAlert,
  unavailablePush,
  type PushAdapter,
} from '../src/api/pushNotifications';
import type { MobilePlatform, MobilePushToken } from '../src/domain/types';
import { reply, routedFetch, type Reply } from '../test-utils/fetch';
import { LUNA } from '../test-utils/fixtures';
import {
  BASE_URL,
  FakePush,
  MemoryStorage,
  PUSH_TOKEN,
  TOKEN,
} from '../test-utils/services';

const REGISTER = 'POST /api/v1/push/mobile-tokens';
const ID = '0b6f1c52-5a7e-4c1b-9d55-2f7a4a1c9e10';
const DELETE = `DELETE /api/v1/push/mobile-tokens/${ID}`;

const registered: MobilePushToken = {
  id: ID,
  platform: 'android',
  provider: 'expo',
  token: PUSH_TOKEN,
  device_label: 'Google Pixel 9',
  created_at: '2026-12-22T10:00:00Z',
  updated_at: '2026-12-22T10:00:00Z',
};

function setup<Adapter extends PushAdapter = FakePush>(
  options: {
    adapter?: Adapter;
    platform?: MobilePlatform;
    routes?: Record<string, Reply | Reply[]>;
  } = {},
) {
  const fetch = routedFetch({
    [REGISTER]: reply(201, registered),
    [DELETE]: reply(204),
    ...options.routes,
  });
  const client = createApiClient({
    baseUrl: BASE_URL,
    fetchImpl: fetch.fetchImpl,
  });
  client.setAuthToken(TOKEN);
  const storage = new MemoryStorage(TOKEN);
  const adapter = (options.adapter ?? new FakePush()) as Adapter;
  const push = createPushNotifications({
    adapter,
    api: createApi(client),
    storage,
    platform: options.platform ?? 'android',
    deviceLabel: 'Google Pixel 9',
  });
  return { push, adapter, storage, fetch, state: () => push.store.getState() };
}

/** A route that answers when told to. */
function slowReply() {
  let respond: (response: FetchResponse) => void = () => {};
  const route: Reply = () =>
    new Promise<FetchResponse>(resolve => {
      respond = resolve;
    });
  return { route, respond: (response: FetchResponse) => respond(response) };
}

/** Let the promises that are ready run. */
const flush = () => new Promise<void>(resolve => setImmediate(resolve));

describe('register', () => {
  it('creates the channels, asks, and registers the token', async () => {
    const { push, adapter, storage, fetch, state } = setup();
    expect(state()).toEqual({ status: 'idle', error: null });

    const registering = push.register();
    expect(state().status).toBe('registering');
    await registering;

    expect(state()).toEqual({ status: 'registered', error: null });
    expect(adapter.channels).toEqual([
      expect.objectContaining({ id: 'geofence_alerts', importance: 'high' }),
      expect.objectContaining({ id: 'battery_alerts', importance: 'default' }),
    ]);
    // Android 13 needs a channel before the question and before the token.
    const [asked] = adapter.requestPermission.mock.invocationCallOrder;
    for (const created of adapter.createChannel.mock.invocationCallOrder) {
      expect(created).toBeLessThan(asked as number);
    }
    expect(fetch.requests(REGISTER).map(({ json }) => json)).toEqual([
      {
        platform: 'android',
        provider: 'expo',
        token: PUSH_TOKEN,
        device_label: 'Google Pixel 9',
      },
    ]);
    expect(storage.pushTokenId).toBe(ID);
  });

  it('iOS has no channels', async () => {
    const { push, adapter, fetch } = setup({ platform: 'ios' });
    await push.register();
    expect(adapter.createChannel).not.toHaveBeenCalled();
    expect(fetch.requests(REGISTER)[0]?.json).toMatchObject({
      platform: 'ios',
    });
  });

  it('does not ask when it was already allowed, or already refused', async () => {
    const granted = setup({ adapter: new FakePush({ permission: 'granted' }) });
    await granted.push.register();
    expect(granted.state().status).toBe('registered');
    expect(granted.adapter.requestPermission).not.toHaveBeenCalled();

    const denied = setup({ adapter: new FakePush({ permission: 'denied' }) });
    await denied.push.register();
    expect(denied.state().status).toBe('denied');
    expect(denied.adapter.requestPermission).not.toHaveBeenCalled();
  });

  it('a refusal registers nothing; asking again can succeed', async () => {
    const { push, adapter, fetch, state } = setup({
      adapter: new FakePush({ answer: 'denied' }),
    });
    await push.register();
    expect(state()).toEqual({ status: 'denied', error: null });
    expect(adapter.getToken).not.toHaveBeenCalled();
    expect(fetch.sent).toHaveLength(0);

    adapter.answer = 'granted';
    await push.register('always');
    expect(state().status).toBe('registered');
  });

  it('a build without push asks nothing', async () => {
    const { push, fetch, state } = setup({ adapter: unavailablePush });
    await push.register();
    expect(state()).toEqual({ status: 'unavailable', error: null });
    expect(fetch.sent).toHaveLength(0);
  });

  it.each([
    [
      'the token',
      (adapter: FakePush) =>
        adapter.getToken.mockRejectedValueOnce(new Error('No projectId')),
      'No projectId',
    ],
    ['the backend', () => {}, 'token must not be empty'],
  ])('reports a failure of %s', async (_name, fail, message) => {
    const { push, adapter, storage, state } = setup({
      routes: { [REGISTER]: reply(400, { error: 'token must not be empty' }) },
    });
    fail(adapter);
    await push.register();
    expect(state()).toEqual({ status: 'error', error: message });
    expect(storage.pushTokenId).toBeNull();
  });

  it('runs once at a time', async () => {
    const { push, fetch } = setup();
    await Promise.all([push.register(), push.register('always')]);
    expect(fetch.requests(REGISTER)).toHaveLength(1);
  });
});

describe('refresh', () => {
  it('notices a permission given in the system settings, without asking', async () => {
    const { push, adapter, state } = setup({
      adapter: new FakePush({ permission: 'denied' }),
    });
    await push.register();
    await push.refresh();
    expect(state().status).toBe('denied');

    adapter.permission = 'granted';
    await push.refresh();
    expect(state().status).toBe('registered');
    expect(adapter.requestPermission).not.toHaveBeenCalled();
  });

  it('never asks, even if the question went unanswered', async () => {
    const { push, adapter } = setup({
      adapter: new FakePush({ answer: 'undetermined' }),
    });
    await push.register();
    await push.refresh();
    expect(adapter.requestPermission).toHaveBeenCalledTimes(1);
  });

  it('tries again after a failure, and does nothing when registered', async () => {
    const { push, fetch, state } = setup({
      routes: {
        [REGISTER]: [
          new TypeError('Network request failed'),
          reply(201, registered),
        ],
      },
    });
    await push.register();
    expect(state().status).toBe('error');
    await push.refresh();
    expect(state().status).toBe('registered');
    await push.refresh();
    expect(fetch.requests(REGISTER)).toHaveLength(2);
  });
});

describe('unregister', () => {
  it('deletes the token with the session, and forgets it', async () => {
    const { push, storage, fetch, state } = setup();
    await push.register();
    await push.unregister();
    expect(fetch.requests(DELETE)).toHaveLength(1);
    expect(fetch.requests(DELETE)[0]?.headers.Authorization).toBe(
      `Bearer ${TOKEN}`,
    );
    expect(storage.pushTokenId).toBeNull();
    expect(state().status).toBe('idle');

    // Nothing left to delete.
    await push.unregister();
    expect(fetch.requests(DELETE)).toHaveLength(1);
  });

  it('deletes the token of an earlier run of the app', async () => {
    const { push, storage, fetch } = setup();
    storage.pushTokenId = ID;
    await push.unregister();
    expect(fetch.requests(DELETE)).toHaveLength(1);
    expect(storage.pushTokenId).toBeNull();
  });

  it('works without the token id having been stored', async () => {
    const warn = jest.spyOn(console, 'warn').mockImplementation(() => {});
    const { push, storage, fetch, state } = setup();
    storage.failSave = true;
    await push.register();
    expect(state().status).toBe('registered');
    expect(warn).toHaveBeenCalled();
    await push.unregister();
    expect(fetch.requests(DELETE)).toHaveLength(1);
    warn.mockRestore();
  });

  it('never rejects, whatever fails', async () => {
    for (const failure of [
      new TypeError('Network request failed'),
      reply(404, { error: 'Mobile push token not found' }),
    ]) {
      const { push, storage } = setup({ routes: { [DELETE]: failure } });
      await push.register();
      await expect(push.unregister()).resolves.toBeUndefined();
      expect(storage.pushTokenId).toBeNull();
    }
  });

  it('waits for a registration on its way, then deletes it', async () => {
    const slow = slowReply();
    const { push, storage, fetch, state } = setup({
      routes: { [REGISTER]: slow.route },
    });
    const registering = push.register();
    await flush();
    expect(fetch.requests(REGISTER)).toHaveLength(1);

    const unregistering = push.unregister();
    await flush();
    expect(fetch.requests(DELETE)).toHaveLength(0);

    slow.respond(reply(201, registered));
    await Promise.all([registering, unregistering]);
    expect(fetch.requests(DELETE)).toHaveLength(1);
    expect(storage.pushTokenId).toBeNull();
    expect(state().status).toBe('idle');
  });

  it('stops a registration that has not been sent yet', async () => {
    let give: (token: string) => void = () => {};
    const { push, adapter, fetch, state } = setup();
    adapter.getToken.mockImplementationOnce(
      () =>
        new Promise(resolve => {
          give = resolve;
        }),
    );
    const registering = push.register();
    await flush();
    // Does not wait for the phone, which may take forever.
    await push.unregister();
    give(PUSH_TOKEN);
    await registering;
    expect(fetch.sent).toHaveLength(0);
    expect(state().status).toBe('idle');
  });
});

it('after a reset the next account registers anew', async () => {
  const { push, fetch, state } = setup();
  await push.register();
  push.reset();
  expect(state().status).toBe('idle');
  await push.register();
  expect(state().status).toBe('registered');
  expect(fetch.requests(REGISTER)).toHaveLength(2);
  expect(fetch.requests(DELETE)).toHaveLength(0);
});

describe('taps', () => {
  const data = {
    alert_id: 'a1',
    device_id: LUNA,
    safe_zone_id: null,
    alert_type: 'low_battery',
    recorded_at: '2026-12-22T10:00:00Z',
  };

  it('reports the pet of an alert, until unsubscribed', () => {
    const { push, adapter } = setup();
    const listener = jest.fn();
    const stop = push.onTap(listener);
    adapter.tap(data);
    expect(listener.mock.calls).toEqual([[LUNA]]);
    stop();
    adapter.tap(data);
    expect(listener).toHaveBeenCalledTimes(1);
  });

  it('ignores anything that is not an alert of a pet', () => {
    for (const other of [
      undefined,
      null,
      'text',
      {},
      { device_id: 7 },
      { device_id: '../../admin' },
    ]) {
      expect(parseTappedAlert(other)).toBeNull();
    }
    expect(parseTappedAlert(data)).toEqual({ device_id: LUNA });
  });
});

describe('createExpoPushAdapter', () => {
  const response = (identifier: string, data: unknown) => ({
    notification: { request: { identifier, content: { data } } },
  });

  function expo(launch: ReturnType<typeof response> | null = null) {
    let listener: ((tapped: ReturnType<typeof response>) => void) | undefined;
    const remove = jest.fn();
    const library = {
      setNotificationChannelAsync: jest.fn(async () => null),
      getPermissionsAsync: jest.fn(async () => ({
        granted: false,
        status: 'undetermined',
      })),
      requestPermissionsAsync: jest.fn(
        async (): ReturnType<ExpoNotifications['requestPermissionsAsync']> => ({
          granted: true,
          status: 'granted',
        }),
      ),
      getExpoPushTokenAsync: jest.fn(async () => ({ data: PUSH_TOKEN })),
      getLastNotificationResponse: jest.fn(() => launch),
      clearLastNotificationResponse: jest.fn(),
      addNotificationResponseReceivedListener: jest.fn(added => {
        listener = added;
        return { remove };
      }),
    } satisfies ExpoNotifications;
    return {
      library,
      remove,
      adapter: createExpoPushAdapter(library, { projectId: 'eas-project' }),
      tap: (tapped: ReturnType<typeof response>) => listener?.(tapped),
    };
  }

  it('registers through the library', async () => {
    const { library, adapter } = expo();
    const { push, state, fetch } = setup({ adapter });
    await push.register();
    expect(state().status).toBe('registered');
    // `AndroidImportance.HIGH` and `.DEFAULT`.
    expect(library.setNotificationChannelAsync.mock.calls).toEqual([
      ['geofence_alerts', { name: 'Safe zone alerts', importance: 6 }],
      ['battery_alerts', { name: 'Battery alerts', importance: 5 }],
    ]);
    expect(library.getExpoPushTokenAsync).toHaveBeenCalledWith({
      projectId: 'eas-project',
    });
    expect(fetch.requests(REGISTER)[0]?.json).toMatchObject({
      token: PUSH_TOKEN,
    });
  });

  it('understands the permission answers, quiet delivery on iOS included', async () => {
    const { library, adapter } = expo();
    await expect(adapter.getPermission()).resolves.toBe('undetermined');
    await expect(adapter.requestPermission()).resolves.toBe('granted');
    library.requestPermissionsAsync.mockResolvedValueOnce({
      granted: false,
      status: 'denied',
      ios: { status: 1 },
    });
    await expect(adapter.requestPermission()).resolves.toBe('denied');
    library.requestPermissionsAsync.mockResolvedValueOnce({
      granted: false,
      status: 'undetermined',
      ios: { status: 3 },
    });
    await expect(adapter.requestPermission()).resolves.toBe('granted');
  });

  it('reports the tap that launched the app once, then the next ones', () => {
    const launch = response('n1', { device_id: LUNA });
    const { library, adapter, tap, remove } = expo(launch);
    const listener = jest.fn();
    const stop = adapter.onTap(listener);
    tap(launch);
    expect(listener.mock.calls).toEqual([[{ device_id: LUNA }]]);
    expect(library.clearLastNotificationResponse).toHaveBeenCalledTimes(1);

    tap(response('n2', { device_id: 'x' }));
    expect(listener).toHaveBeenCalledTimes(2);
    stop();
    expect(remove).toHaveBeenCalled();
  });
});
