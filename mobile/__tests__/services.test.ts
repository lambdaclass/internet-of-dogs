/**
 * The app's own push notifications (`systemPush`), which every other test
 * replaces: they depend on the `EXPO_PROJECT_ID` of the build.
 */

import type * as ExpoNotificationsModule from 'expo-notifications';

import type * as ConfigModule from '../src/config';
import type * as ServicesModule from '../src/services';
import { reply, routedFetch } from '../test-utils/fetch';
import { MemoryCacheStorage, MemoryStorage } from '../test-utils/services';

const PROJECT_ID = '3f2504e0-4f89-41d3-9a0c-0305e82c3301';
const REGISTER = 'POST /api/v1/push/mobile-tokens';

/** The services of a build with this `EXPO_PROJECT_ID`, and its library. */
function build(expoProjectId: string | null) {
  jest.resetModules();
  jest.doMock('../src/config', () => {
    const actual = jest.requireActual<typeof ConfigModule>('../src/config');
    return { ...actual, config: { ...actual.config, expoProjectId } };
  });
  const library =
    jest.requireMock<jest.Mocked<typeof ExpoNotificationsModule>>(
      'expo-notifications',
    );
  const { createApiClient } =
    require('../src/api/client') as typeof import('../src/api/client');
  const { createAppServices } =
    require('../src/services') as typeof ServicesModule;

  const fetch = routedFetch({
    [REGISTER]: reply(201, { id: '0b6f1c52-5a7e-4c1b-9d55-2f7a4a1c9e10' }),
  });
  const { push } = createAppServices({
    client: createApiClient({
      baseUrl: 'http://10.0.2.2:8080',
      fetchImpl: fetch.fetchImpl,
    }),
    storage: new MemoryStorage(),
    cacheStorage: new MemoryCacheStorage(),
  });
  return { library, push, fetch };
}

afterEach(() => {
  jest.dontMock('../src/config');
  jest.resetModules();
});

it('without a project, push notifications are not available', async () => {
  const { library, push, fetch } = build(null);
  const stop = push.onTap(jest.fn());
  await push.register('always');
  stop();

  expect(push.store.getState()).toEqual({ status: 'unavailable', error: null });
  expect(fetch.requests(REGISTER)).toHaveLength(0);
  for (const used of Object.values(library)) {
    if (jest.isMockFunction(used)) {
      expect(used).not.toHaveBeenCalled();
    }
  }
});

it('with one, they go through expo-notifications', async () => {
  const { library, push, fetch } = build(PROJECT_ID);
  await push.register();

  expect(push.store.getState()).toEqual({ status: 'registered', error: null });
  expect(library.getExpoPushTokenAsync).toHaveBeenCalledWith({
    projectId: PROJECT_ID,
  });
  expect(fetch.requests(REGISTER)[0]?.json).toMatchObject({
    provider: 'expo',
    token: 'ExponentPushToken[jest]',
  });

  push.onTap(jest.fn());
  expect(library.addNotificationResponseReceivedListener).toHaveBeenCalled();
});
